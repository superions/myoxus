import {
  prepareTemplateValues,
  formatTemplateCreationValues,
  applyNativeTemplateValues,
  type TemplatePreparationOptions,
} from "../../template-doc/services/template-preparation";
import { TagStore } from "../../tag/stores/tag";
import { waitForDocumentVersionSync } from "../../doc-versioning/document-sync";
import { DebugLogger } from "@myoxus/debug";
import { Unreachable } from "@myoxus/env/constant";
import { LiveData, ObjectPool, Service } from "@myoxus/infra";
import { replaceIdMiddleware } from "@virgultum/editor/shared/adapters";
import {
  remapDocumentFieldIdentities,
  type MyoxusTextAttributes,
} from "@virgultum/editor/shared/types";
import {
  type DeltaInsert,
  Slice,
  Text,
  Transformer,
} from "@virgultum/editor/store";
import { combineLatest, map, type Subscription } from "rxjs";
import { isEqual } from "lodash-es";
import { nanoid } from "nanoid";
import {
  applyUpdate,
  Doc as YDoc,
  Map as YMap,
  Array as YArray,
  encodeStateAsUpdate,
  type Transaction,
} from "yjs";

import { initDocFromProps } from "../../../editor/initialization";
import {
  isSupportedEmailFile,
  normalizeEmailFilename,
} from "../../../editor/attachment-viewer/attachment-actions";
import {
  isSupportedPresentationFile,
  normalizePresentationFilename,
} from "../../../editor/virgultum/doc-editor/office-block-insert";
import { getMyoxusWorkspaceSchema } from "../../workspace/global-schema";
import type { NativeTemplateContent } from "../../template-doc/services/native-bundle";
import { captureTemplateSource } from "../../template-doc/services/template-source-capture";
import { TemplateDocService } from "../../template-doc/services/template-doc";
import type {
  TemplateTitlePolicy,
  TemplateSourceClassification,
} from "../../template-doc/services/source-metadata";
import { type RegionalFormatPreferences } from "../../i18n";
import { FolderStore } from "../../organize/stores/folder";
import type { TemplateCreationContext } from "../../template-doc/services/template-instantiation";
import {
  TemplateInstantiationError,
  waitForTemplateOperation,
} from "../../template-doc/services/template-instantiation-error";
import {
  inspectTemplateSnapshot,
  MEMBER_REPEAT_SOURCE,
  scalarTemplateVariables,
  validateTemplateRepeats,
  type TemplateVariables,
  type TemplateTextLocation,
} from "./template-repeat";
import type { Doc } from "../entities/doc";
import type { DocRecord } from "../entities/record";
import { DocRecordList } from "../entities/record-list";
import { DocCreated, DocInitialized } from "../events";
import type { DocCreateMiddleware } from "../providers/doc-create-middleware";
import { DocScope } from "../scopes/doc";
import type { DocPropertiesStore } from "../stores/doc-properties";
import {
  type DocsStore,
  isNativeMetadataPropertyKey,
  type ResolvedDocEditorKind,
} from "../stores/docs";
import type { DocCreateOptions } from "../types";
import { DocService } from "./doc";
import { getDuplicatedDocTitle } from "./duplicate-title";
import { WorkspaceService } from "../../workspace/services/workspace";
import { WorkspaceServerService } from "../../server/services/workspace-server";
import {
  createWorkbookMutation,
  DocumentEditorKind,
  getDocumentEditorKindQuery,
} from "@myoxus/graphql";
import {
  createTextDoc as createTextDocApi,
  duplicateTextDoc as duplicateTextDocApi,
  instantiateTextDocTemplate as instantiateTextDocTemplateApi,
  renameTextDoc as renameTextDocApi,
  type TextDocImportResponse,
} from "../../text-doc/api";
import { WorkbookImport } from "../../workbook/import";
import { WorkbookReader } from "../../workbook/reader";
import { FetchService } from "../../server/services/fetch";
import { GuardService } from "../../permissions/services/guard";
import {
  allOptionalTemplateVariableNames,
  templateVariableCapabilities,
  type TemplateDateInput,
  replaceTemplateVariables,
  templateVariableRanges,
} from "./template-variables";

export type TemplateCheckDiagnostic = TemplateTextLocation & {
  start: number;
  length: number;
  name?: string;
  status: "available" | "application" | "input" | "context" | "error";
  reason?:
    | import("../../template-doc/services/template-instantiation-error").TemplateInstantiationFailure
    | "unknown-token";
};
export type TemplateCheckResult = Awaited<
  ReturnType<DocsService["checkTemplate"]>
>;

import {
  normalizeTemplateInputs,
  initializeTemplateDocumentFields,
  templateInputNames,
  type RequestTemplateInputs,
  type TemplateInputValues,
} from "../../template-doc/services/template-inputs";
import { prepareTemplateTextProtection } from "../../template-doc/services/template-text-protection";
import { createReadonlySnapshotWorkspace } from "./readonly-snapshot-workspace";
import { removeUnboundTemplateReferences } from "./native-template-references";

interface ApplyTemplateOptions {
  inputValues?: TemplateInputValues;
  requestInputs?: RequestTemplateInputs;
  creationContext: TemplateCreationContext;
  sourceDocId: string;
  targetDocId?: string;
  title?:
    | string
    | ((
        sourceTitle: string,
        titlePolicy: TemplateTitlePolicy,
      ) => string | undefined);
  variables: TemplateVariables;
  regionalPreferences: RegionalFormatPreferences;
  /** Explicit application day/instant, never reconstructed from formatted text. */
  applicationDate?: TemplateDateInput;
  signal?: AbortSignal;
}

type TemplateDocCreateOptions = Omit<
  DocCreateOptions,
  "isTemplate" | "skipInit"
>;

/** Recovery carries the original target, never a reason to allocate a second
 * document after an ambiguous ACK. The underlying error is not user copy. */
export class DocProvisioningError extends Error {
  constructor(readonly docId: string) {
    super("DOC_PROVISIONING_INCOMPLETE");
    this.name = "DocProvisioningError";
  }
}

type DocSliceSnapshot = NonNullable<ReturnType<Transformer["sliceToSnapshot"]>>;

const logger = new DebugLogger("DocsService");
// A host cache identity inside each real Doc, distinct from anonymous readonly
// stores used by linked-document/BPMN previews. It is never a document ID.
const READONLY_DOC_HOST_ID = "core:readonly-doc-host";

export type ConversionWarning = { code: string; count: number };
export type OfficeImportMode = "text_doc" | "page";
export type DocxImportErrorReason =
  | "format"
  | "empty"
  | "size"
  | "policy"
  | "permission"
  | "unavailable"
  | "conversion"
  | "password_required"
  | "invalid_password"
  | "unknown";
export type OfficeBlocksImportResult =
  | {
      ok: true;
      payload: import("../../../editor/virgultum/doc-editor/office-block-insert").OfficeBlocksPayload;
    }
  | { ok: false; reason: DocxImportErrorReason };
export type DocxImportAttempt = {
  attemptId: string;
  workspaceId: string;
  workspaceName: string;
  origin: string;
  filename?: string;
  mode?: OfficeImportMode;
} & (
  | { status: "selecting" | "importing" }
  | {
      status: "complete";
      id: string;
      title: string;
      warnings: ConversionWarning[];
      ready: boolean;
      detached?: boolean;
    }
  | {
      status: "error";
      reason: DocxImportErrorReason;
      canRetryWithPassword?: boolean;
    }
);

export type PptxImportErrorReason =
  | "format"
  | "encrypted"
  | "empty"
  | "size"
  | "permission"
  | "unavailable"
  | "conversion"
  | "unknown";
export type PptxImportAttempt = {
  attemptId: string;
  workspaceId: string;
  workspaceName: string;
  origin: string;
  filename?: string;
} & (
  | { status: "selecting" | "importing" }
  | {
      status: "complete";
      id: string;
      title: string;
      slideCount: number;
      warnings: ConversionWarning[];
      bestEffort: boolean;
      ready: boolean;
      detached?: boolean;
    }
  | {
      status: "error";
      reason: PptxImportErrorReason;
    }
);

export interface EmailAddress {
  readonly name?: string;
  readonly address: string;
}

export interface EmailPreviewAttachment {
  readonly filename: string;
  readonly mime: string;
  readonly size: number;
}

export interface EmailSkippedAttachment {
  readonly filename: string;
  readonly mime: string;
  readonly reason: string;
}

export interface EmailPreviewDocument {
  readonly subject: string;
  readonly format: string;
  readonly from: readonly EmailAddress[];
  readonly to: readonly EmailAddress[];
  readonly cc: readonly EmailAddress[];
  readonly date?: string;
  readonly messageId?: string;
  readonly blocks: readonly import("../../../editor/attachment-viewer/shared/structured-preview-blocks").StructuredPreviewBlock[];
  readonly attachments: readonly EmailPreviewAttachment[];
  readonly remoteImagesBlocked: boolean;
  readonly remoteImagesBlockedCount: number;
  readonly warnings: readonly ConversionWarning[];
  readonly truncated: boolean;
}

export type EmailImportMode = "page" | "attachment_page";

export type EmailImportErrorReason =
  | "format"
  | "empty"
  | "size"
  | "mime_policy"
  | "quota"
  | "permission"
  | "unavailable"
  | "invalid_folder"
  | "unreadable"
  | "unknown";

export type EmailPreviewOutcome =
  | { readonly status: "ready"; readonly document: EmailPreviewDocument }
  | { readonly status: "offline" | "empty" | "unreadable" };

export type EmailImportOutcome =
  | {
      readonly status: "complete";
      readonly workspaceId: string;
      readonly id: string;
      readonly title: string;
      readonly filename?: string;
      readonly warnings: readonly ConversionWarning[];
      readonly attachmentsImported: number;
      readonly attachmentsSkipped: number;
      readonly skippedAttachments: readonly EmailSkippedAttachment[];
      readonly remoteImagesBlocked: boolean;
      readonly remoteImagesBlockedCount: number;
      readonly ready: boolean;
    }
  | {
      readonly status: "error";
      readonly reason: EmailImportErrorReason;
    };

const MAX_EMAIL_UPLOAD_BYTES = 50 * 1024 * 1024;

function isEmailAddressList(value: unknown): value is EmailAddress[] {
  return (
    Array.isArray(value) &&
    value.every(
      (entry) =>
        Boolean(entry) &&
        typeof entry === "object" &&
        typeof (entry as { address?: unknown }).address === "string" &&
        ((entry as { name?: unknown }).name === undefined ||
          typeof (entry as { name?: unknown }).name === "string"),
    )
  );
}

const MAX_EMAIL_PREVIEW_BLOCK_DEPTH = 16;

function isStructuredPreviewInline(value: unknown): boolean {
  if (!value || typeof value !== "object") return false;
  const run = value as Record<string, unknown>;
  return (
    typeof run.text === "string" &&
    (run.bold === undefined || typeof run.bold === "boolean") &&
    (run.italic === undefined || typeof run.italic === "boolean") &&
    (run.strike === undefined || typeof run.strike === "boolean") &&
    (run.code === undefined || typeof run.code === "boolean") &&
    (run.link === undefined || typeof run.link === "string") &&
    (run.footnoteLabel === undefined || typeof run.footnoteLabel === "string")
  );
}

function isStructuredPreviewInlineList(value: unknown): boolean {
  return Array.isArray(value) && value.every(isStructuredPreviewInline);
}

function isStructuredPreviewBlock(value: unknown, depth = 0): boolean {
  if (
    depth >= MAX_EMAIL_PREVIEW_BLOCK_DEPTH ||
    !value ||
    typeof value !== "object"
  ) {
    return false;
  }
  const block = value as Record<string, unknown>;
  switch (block.kind) {
    case "heading":
      return (
        typeof block.level === "number" &&
        Number.isFinite(block.level) &&
        isStructuredPreviewInlineList(block.text)
      );
    case "paragraph":
    case "quote":
      return isStructuredPreviewInlineList(block.text);
    case "list":
      return (
        typeof block.listKind === "string" &&
        Array.isArray(block.items) &&
        block.items.every((item) => {
          if (!item || typeof item !== "object") return false;
          const entry = item as Record<string, unknown>;
          return (
            isStructuredPreviewInlineList(entry.text) &&
            (entry.checked === undefined ||
              typeof entry.checked === "boolean") &&
            (entry.children === undefined ||
              (Array.isArray(entry.children) &&
                entry.children.every((child) =>
                  isStructuredPreviewBlock(child, depth + 1),
                )))
          );
        })
      );
    case "callout":
      return (
        (block.title === undefined || typeof block.title === "string") &&
        isStructuredPreviewInlineList(block.text) &&
        (block.children === undefined ||
          (Array.isArray(block.children) &&
            block.children.every((child) =>
              isStructuredPreviewBlock(child, depth + 1),
            )))
      );
    case "code":
      return (
        typeof block.text === "string" &&
        (block.language === undefined || typeof block.language === "string")
      );
    case "table":
      return (
        typeof block.headerRows === "number" &&
        Number.isSafeInteger(block.headerRows) &&
        block.headerRows >= 0 &&
        Array.isArray(block.rows) &&
        block.rows.every(
          (row) =>
            Array.isArray(row) &&
            row.every((cell) => isStructuredPreviewInlineList(cell)),
        )
      );
    case "image":
      return (
        typeof block.dataUri === "string" &&
        typeof block.mime === "string" &&
        typeof block.alt === "string"
      );
    case "divider":
      return true;
    case "bookmark":
      return typeof block.url === "string" && typeof block.title === "string";
    default:
      return false;
  }
}

export function isEmailPreviewDocument(
  value: unknown,
): value is EmailPreviewDocument {
  if (!value || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.subject === "string" &&
    typeof record.format === "string" &&
    isEmailAddressList(record.from) &&
    isEmailAddressList(record.to) &&
    isEmailAddressList(record.cc) &&
    (record.date === undefined || typeof record.date === "string") &&
    (record.messageId === undefined || typeof record.messageId === "string") &&
    Array.isArray(record.blocks) &&
    record.blocks.every((block) => isStructuredPreviewBlock(block)) &&
    Array.isArray(record.attachments) &&
    record.attachments.every(
      (att) =>
        Boolean(att) &&
        typeof att === "object" &&
        typeof (att as { filename?: unknown }).filename === "string" &&
        typeof (att as { mime?: unknown }).mime === "string" &&
        typeof (att as { size?: unknown }).size === "number" &&
        Number.isFinite((att as { size: number }).size) &&
        (att as { size: number }).size >= 0,
    ) &&
    typeof record.remoteImagesBlocked === "boolean" &&
    typeof record.remoteImagesBlockedCount === "number" &&
    Number.isSafeInteger(record.remoteImagesBlockedCount) &&
    record.remoteImagesBlockedCount >= 0 &&
    Array.isArray(record.warnings) &&
    record.warnings.every(
      (warning) =>
        Boolean(warning) &&
        typeof warning === "object" &&
        typeof (warning as { code?: unknown }).code === "string" &&
        Number.isSafeInteger((warning as { count?: unknown }).count) &&
        (warning as { count: number }).count > 0,
    ) &&
    typeof record.truncated === "boolean"
  );
}

type PendingOfficePasswordRetry =
  | {
      attemptId: string;
      kind: "file";
      file: File;
      origin: string;
      mode: OfficeImportMode;
      folderId?: string;
      onPasswordRetryComplete?: (docId: string) => void;
    }
  | {
      attemptId: string;
      kind: "blob";
      blobKey: string;
      filename: string;
      origin: string;
      mode: OfficeImportMode;
      declaredMime?: string;
      sourceDocId?: string;
    };

export class DocsService extends Service {
  private readonly templateAbort = new AbortController();
  readonly docxImport$ = new LiveData<DocxImportAttempt | null>(null);
  readonly pptxImport$ = new LiveData<PptxImportAttempt | null>(null);
  private pptxRequest: Promise<PptxImportAttempt | null> | null = null;
  private docxRequest: Promise<DocxImportAttempt | null> | null = null;
  private docxDisposed = false;
  /** Ephemeral in-memory file/blob handle retained ONLY while an active
   * password prompt is open; never persists passwords and cleared on finish/cancel/dispose. */
  private pendingOfficePasswordRetry: PendingOfficePasswordRetry | null = null;

  override dispose() {
    // Closing a workspace does not cancel an uncertain mutating HTTP request.
    // Its retained notification can still offer the originating workspace.
    this.workbookImport.dispose();
    this.docxDisposed = true;
    this.pendingOfficePasswordRetry = null;
    this.templateAbort.abort(new TemplateInstantiationError("cancelled"));
    super.dispose();
  }
  list = this.framework.createEntity(DocRecordList);

  pool = new ObjectPool<string, Doc>({
    onDelete(obj) {
      obj.scope.dispose();
    },
  });

  private readonly readonlyPool = new ObjectPool<string, Doc>({
    onDelete(doc) {
      const page = doc.virgultumDoc;
      doc.scope.dispose();
      page.doc.removeStore({ id: READONLY_DOC_HOST_ID, readonly: true });
      page.dispose();
    },
  });

  /**
   * Get all property values of a property, used for search
   *
   * Results may include docs in trash or deleted docs
   * Legacy property data such as old `journal` will not be included in the values
   */
  propertyValues$(propertyKey: string) {
    if (isNativeMetadataPropertyKey(propertyKey)) {
      return this.store.watchNativeMetadataPropertyValues(propertyKey);
    }
    return combineLatest([
      this.store.watchDocIds(),
      this.docPropertiesStore.watchPropertyAllValues(propertyKey),
    ]).pipe(
      map(([docIds, propertyValues]) => {
        const result = new Map<string, string | undefined>();
        for (const docId of docIds) {
          result.set(docId, propertyValues.get(docId));
        }
        return result;
      }),
    );
  }

  /**
   * used for search
   */
  allDocsCreatedDate$() {
    return this.store.watchAllDocCreateDate();
  }

  /**
   * used for search
   */
  allDocsUpdatedDate$() {
    return this.store.watchAllDocUpdatedDate();
  }

  allDocsTagIds$() {
    return LiveData.computed((get) =>
      Array.from(get(this.list.docsMap$).values(), (record) => ({
        id: record.id,
        tags: get(record.tagIds$),
        confirmed: get(record.tagState$).ids !== null,
      })),
    );
  }

  allDocIds$() {
    return this.store.watchDocIds();
  }

  allNonTrashDocIds$() {
    return this.store.watchNonTrashDocIds();
  }

  allTrashDocIds$() {
    return this.store.watchTrashDocIds();
  }

  private readonly workbookImport = new WorkbookImport({
    workspaceId: () => this.framework.get(WorkspaceService).workspace.id,
    transport: () =>
      this.framework
        .get(WorkspaceServerService)
        .server?.scope.get(FetchService),
    canCreate: async () =>
      Boolean(
        await this.framework.get(GuardService).can("Workspace_CreateDoc"),
      ),
    read: async (id, signal) => {
      this.store.markLocalEditorKindCreated(id, "workbook");
      await this.list.doc$(id).waitFor(Boolean, signal);
      const reader = this.workbookReader(id);
      if (!reader) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
      return reader.info(signal);
    },
  });

  readonly xlsxImport$ = this.workbookImport.state$;

  isXlsxImportBusy(): boolean {
    return this.workbookImport.isBusy();
  }

  /** Start a workspace-owned single-flight XLSX import and return its operation ID. */
  startXlsxImport(
    select: Parameters<WorkbookImport["start"]>[0],
    options?: Parameters<WorkbookImport["start"]>[1],
  ) {
    return this.workbookImport.start(select, options);
  }

  /** Run a workspace-owned single-flight XLSX import to completion. */
  importXlsx(
    select: Parameters<WorkbookImport["import"]>[0],
    options?: Parameters<WorkbookImport["import"]>[1],
  ) {
    return this.workbookImport.import(select, options);
  }

  retryXlsxImport(operationId: string) {
    this.workbookImport.retry(operationId);
  }

  cancelXlsxImport(operationId: string) {
    this.workbookImport.cancel(operationId);
  }

  dismissXlsxImportResult(operationId: string) {
    this.workbookImport.dismissTerminal(operationId);
  }

  /** A blank workbook is created atomically on the server. Wait for the
   * membership signal so routing never bootstraps a local Page for its key. */
  async createWorkbook(operationId: string, title: string, folderId?: string) {
    const server = this.framework.get(WorkspaceServerService).server;
    if (!server) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    const workspaceId = this.framework.get(WorkspaceService).workspace.id;
    const signal = AbortSignal.timeout(30000);
    const { createWorkbook: id } = await server.gql({
      query: createWorkbookMutation,
      variables: { input: { operationId, title, workspaceId, folderId } },
      context: { signal },
    });
    this.store.markLocalEditorKindCreated(id, "workbook");
    await this.list.doc$(id).waitFor(Boolean, signal);
    return id;
  }

  /** A blank native Text document is created atomically on the server. Wait for
   * root membership so routing never bootstraps a Virgultum Page for its key. */
  async createTextDoc(options?: {
    title?: string;
    folderId?: string;
    locale?: string;
    signal?: AbortSignal;
  }) {
    const server = this.framework.get(WorkspaceServerService).server;
    if (!server || !this.store.isServerBackedWorkspace()) {
      throw new Error("MIX_TEXT_DOC_UNAVAILABLE");
    }
    const workspaceId = this.framework.get(WorkspaceService).workspace.id;
    const timeout = AbortSignal.timeout(30_000);
    const signal = options?.signal
      ? AbortSignal.any([options.signal, timeout])
      : timeout;
    const created = await createTextDocApi(
      server,
      {
        workspaceId,
        title: options?.title,
        folderId: options?.folderId,
        locale: options?.locale,
      },
      signal,
    );
    this.store.markLocalEditorKindCreated(created.docId, "text_document");
    await this.list.doc$(created.docId).waitFor(Boolean, signal);
    return created.docId;
  }

  /** Duplicate a server-backed native Text document without mounting a Virgultum store. */
  async duplicateTextDoc(
    sourceDocId: string,
    options?: {
      title?: string;
      folderId?: string;
      editCopy?: boolean;
      discardMailMerge?: boolean;
      signal?: AbortSignal;
    },
  ) {
    const server = this.framework.get(WorkspaceServerService).server;
    if (!server || !this.store.isServerBackedWorkspace()) {
      throw new Error("MIX_TEXT_DOC_UNAVAILABLE");
    }
    const workspaceId = this.framework.get(WorkspaceService).workspace.id;
    const timeout = AbortSignal.timeout(30_000);
    const signal = options?.signal
      ? AbortSignal.any([options.signal, timeout])
      : timeout;
    const duplicated = await duplicateTextDocApi(
      server,
      {
        workspaceId,
        docId: sourceDocId,
        title: options?.title,
        folderId: options?.folderId,
        editCopy: options?.editCopy ?? false,
        discardMailMerge: options?.discardMailMerge ?? false,
      },
      signal,
    );
    this.store.markLocalEditorKindCreated(duplicated.docId, "text_document");
    await this.list.doc$(duplicated.docId).waitFor(Boolean, signal);
    return duplicated.docId;
  }

  /**
   * Instantiate a clean editable `.docx` `TextDocument` from an existing
   * workspace `TextDocument` template (or `.dotx`/`.dotm`) without opening a
   * Virgultum store.
   */
  async instantiateTextDocTemplate(
    templateDocId: string,
    options?: {
      title?: string;
      folderId?: string;
      signal?: AbortSignal;
    },
  ): Promise<string> {
    const server = this.framework.get(WorkspaceServerService).server;
    if (!server || !this.store.isServerBackedWorkspace()) {
      throw new TemplateInstantiationError("local-only-incompatible");
    }
    const workspaceId = this.framework.get(WorkspaceService).workspace.id;
    const deadline = new AbortController();
    const timer = setTimeout(
      () => deadline.abort(new TemplateInstantiationError("sync-timeout")),
      30_000,
    );
    const signal = AbortSignal.any([
      this.templateAbort.signal,
      deadline.signal,
      ...(options?.signal ? [options.signal] : []),
    ]);
    try {
      const created = await waitForTemplateOperation(
        instantiateTextDocTemplateApi(
          server,
          {
            workspaceId,
            templateDocId,
            title: options?.title,
            folderId: options?.folderId,
          },
          signal,
        ),
        signal,
      );
      this.store.markLocalEditorKindCreated(created.docId, "text_document");
      await waitForTemplateOperation(
        this.list.doc$(created.docId).waitFor(Boolean, signal),
        signal,
      );
      return created.docId;
    } finally {
      clearTimeout(timer);
    }
  }

  /**
   * Instantiate a clean editable `.docx` `TextDocument` directly from an
   * uploaded standalone `.dotx`/`.dotm` file without leaving a template copy
   * in the workspace.
   */
  async instantiateTextDocFromDotxFile(
    file: File,
    options?: {
      password?: string;
      title?: string;
      folderId?: string;
      signal?: AbortSignal;
    },
  ): Promise<TextDocImportResponse> {
    const server = this.framework.get(WorkspaceServerService).server;
    if (!server || !this.store.isServerBackedWorkspace()) {
      throw Object.assign(new Error("MIX_TEXT_DOC_UNAVAILABLE"), {
        code: "unavailable",
        status: 503,
      });
    }
    const workspaceId = this.framework.get(WorkspaceService).workspace.id;
    // Align client timeout with server multipart read (60s) + import worker (120s).
    const timeout = AbortSignal.timeout(180_000);
    const signal = options?.signal
      ? AbortSignal.any([options.signal, timeout])
      : timeout;
    const body = new FormData();
    body.append("file", file, file.name || "template.dotx");
    body.append("instantiateTemplate", "true");
    if (options?.password !== undefined) {
      body.append("password", options.password);
    }
    if (options?.title?.trim()) {
      body.append("title", options.title.trim());
    }
    if (options?.folderId?.trim()) {
      body.append("folderId", options.folderId.trim());
    }
    const response = await server.scope
      .get(FetchService)
      .fetch(
        `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/import/text-doc`,
        {
          method: "POST",
          body,
          signal,
        },
      );
    signal.throwIfAborted();
    if (!response.ok) {
      let code: string | undefined;
      let message = `Text document template instantiation failed (${response.status})`;
      try {
        const payload = (await response.json()) as {
          code?: unknown;
          message?: unknown;
        };
        if (typeof payload.code === "string" && payload.code) {
          code = payload.code;
        }
        if (typeof payload.message === "string" && payload.message) {
          message = payload.message;
        }
      } catch {
        // Retain HTTP status when response body is not JSON.
      }
      throw Object.assign(new Error(message), {
        code,
        status: response.status,
      });
    }
    const created = (await response.json()) as TextDocImportResponse;
    if (!created || typeof created.id !== "string" || !created.id) {
      throw Object.assign(
        new Error("Invalid text document template response"),
        {
          code: "invalid_response",
          status: 502,
        },
      );
    }
    this.store.markLocalEditorKindCreated(created.id, "text_document");
    await this.list.doc$(created.id).waitFor(Boolean, signal);
    return created;
  }

  /** Authoritatively resolve a document's editor kind before template or mutation boundaries. */
  async resolveDocEditorKindAuthoritative(
    docId: string,
    signal?: AbortSignal,
  ): Promise<ResolvedDocEditorKind | null> {
    return this.resolveAuthoritativeEditorKind(docId, signal);
  }

  /** Resolve the authoritative server editor kind without binding a format-specific reader. */
  async getDocumentEditorKind(
    docId: string,
    signal?: AbortSignal,
  ): Promise<DocumentEditorKind | undefined> {
    const server = this.framework.get(WorkspaceServerService).server;
    if (!server) return undefined;
    const workspaceId = this.framework.get(WorkspaceService).workspace.id;
    const { workspace } = await server.gql({
      query: getDocumentEditorKindQuery,
      variables: { workspaceId, docId },
      context: signal ? { signal } : undefined,
    });
    signal?.throwIfAborted();
    return workspace?.doc?.editorKind;
  }

  private async resolveAuthoritativeEditorKind(
    docId: string,
    signal?: AbortSignal,
  ): Promise<ResolvedDocEditorKind | null> {
    if (typeof this.store.resolveConfirmedDocEditorKind !== "function") {
      return typeof this.store.resolveDocEditorKind === "function"
        ? this.store.resolveDocEditorKind(docId)
        : "standard";
    }
    const confirmed = this.store.resolveConfirmedDocEditorKind(docId);
    if (confirmed !== null) {
      return confirmed;
    }
    if (
      BUILD_CONFIG.isElectron &&
      this.framework.getOptional(GuardService)?.hasConfirmedDesktopPage(docId)
    ) {
      return "standard";
    }
    const serverKind = await this.getDocumentEditorKind(docId, signal);
    if (serverKind === DocumentEditorKind.STANDARD) return "standard";
    if (serverKind === DocumentEditorKind.WORKBOOK) return "workbook";
    if (serverKind === DocumentEditorKind.TEXT_DOCUMENT) return "text_document";
    return null;
  }

  /** Resolve the native editor before opening a Page store. Local documents have no server reader. */
  workbookReader(
    docId: string,
    historyId?: string,
    locale?: string,
    calcTable?: import("@myoxus/graphql").CalcLinkInput,
  ) {
    const server = this.framework.get(WorkspaceServerService).server;
    if (!server) return null;
    const { id, engine } = this.framework.get(WorkspaceService).workspace;
    return new WorkbookReader(
      server,
      id,
      docId,
      engine.doc,
      historyId,
      locale,
      calcTable,
    );
  }

  resolveDocKind(id: string) {
    return this.store.resolveDocKind(id);
  }

  docKind$(id: string) {
    return this.store.watchDocKind(id);
  }

  editorKind$(id: string) {
    return this.store.watchDocEditorKind(id);
  }

  docKinds$() {
    return this.store.watchDocKinds();
  }

  allDocTitle$() {
    return this.store.watchAllDocTitle();
  }

  /** Application reads refresh canonical metadata; native-local sources use their offline properties. */
  readTemplateClassification(id: string, signal?: AbortSignal) {
    return this.store.readDocTemplateClassification(id, signal);
  }

  /** Custom-source changes preserve current defaults; Registry metadata stays in Admin. */
  async setTemplateClassification(
    id: string,
    category: string | null,
    tags: string[] | null,
  ) {
    if (category?.trim().toLowerCase() === "building-blocks") {
      const signal = AbortSignal.any([
        this.templateAbort.signal,
        AbortSignal.timeout(30_000),
      ]);
      const editorKind = await this.resolveAuthoritativeEditorKind(id, signal);
      if (editorKind !== "standard") {
        throw new TemplateInstantiationError("building-block-source");
      }
    }
    const templates = this.framework.get(TemplateDocService);
    await templates.assertCustomClassificationChange(id, category);
    await this.store.setDocTemplateClassification(id, category, tags);
    templates.invalidateTemplateSuggestions();
  }

  moveManyToTrash(docIds: string[]) {
    const uniqueDocIds = Array.from(new Set(docIds)).filter(Boolean);
    if (uniqueDocIds.length === 0) {
      return;
    }
    const trashDate = Date.now();
    this.store.setManyDocMeta(
      uniqueDocIds.map((id) => ({
        id,
        meta: { trash: true, trashDate },
      })),
    );
  }

  removeManyFromRootMeta(docIds: string[]) {
    this.store.removeManyDocMeta(docIds);
  }

  constructor(
    private readonly store: DocsStore,
    private readonly docPropertiesStore: DocPropertiesStore,
    private readonly docCreateMiddlewares: DocCreateMiddleware[],
  ) {
    super();
  }

  isDocxImportBusy(): boolean {
    return Boolean(this.docxRequest);
  }

  isPptxImportBusy(): boolean {
    return Boolean(this.pptxRequest);
  }

  /**
   * One workspace-owned picker/request lifetime. Defaults to native
   * `Textdokument` import (`mode: "text_doc"`, `/docs/import/text-doc`); passes
   * `mode: "page"` for explicit secondary conversion into a Myoxus Page
   * (`/docs/import/office`). Repeated triggers share the active attempt; only a
   * server-acknowledged key is ever opened locally.
   */
  importDocx(
    select: () => Promise<File | undefined>,
    origin: string,
    options?: {
      password?: string;
      mode?: OfficeImportMode;
      folderId?: string;
      onPasswordRetryComplete?: (docId: string) => void;
    },
  ) {
    if (this.docxRequest) return this.docxRequest;
    const previous = this.docxImport$.value;
    if (previous?.status === "error" && previous.reason === "unknown")
      return Promise.resolve(previous);
    this.pendingOfficePasswordRetry = null;
    const mode: OfficeImportMode = options?.mode ?? "text_doc";
    const workspace = this.framework.get(WorkspaceService).workspace;
    const server = this.framework.get(WorkspaceServerService).server;
    const context = {
      attemptId: nanoid(),
      workspaceId: workspace.id,
      workspaceName: workspace.name$.value ?? "",
      origin,
      mode,
    };
    this.docxImport$.next({ ...context, status: "selecting" });
    const request = (async (): Promise<DocxImportAttempt | null> => {
      let filename: string | undefined;
      let selectedFile: File | undefined;
      let sent = false;
      const fail = (reason: DocxImportErrorReason) => {
        const retryable =
          (reason === "password_required" || reason === "invalid_password") &&
          Boolean(selectedFile) &&
          !this.docxDisposed;
        this.pendingOfficePasswordRetry =
          retryable && selectedFile
            ? {
                attemptId: context.attemptId,
                kind: "file",
                file: selectedFile,
                origin,
                mode,
                folderId: options?.folderId,
                onPasswordRetryComplete: options?.onPasswordRetryComplete,
              }
            : null;
        const result: DocxImportAttempt = {
          ...context,
          filename,
          status: "error",
          reason,
          ...(retryable ? { canRetryWithPassword: true } : {}),
        };
        this.docxImport$.next(result);
        return result;
      };
      try {
        if (workspace.flavour === "local" || !server || !navigator.onLine)
          return fail("unavailable");
        let file: File | undefined;
        try {
          file = await select();
        } catch (error) {
          if (error instanceof Error && error.name === "AbortError") {
            this.docxImport$.next(null);
            return null;
          }
          throw error;
        }
        if (this.docxDisposed) {
          this.docxImport$.next(null);
          return null;
        }
        if (!file) {
          this.docxImport$.next(null);
          return null;
        }
        selectedFile = file;
        filename = file.name;
        const normalizedName = this.normalizeOfficeUploadFilename(file, mode);
        if (!normalizedName) return fail("format");
        if (
          !(await this.framework.get(GuardService).can("Workspace_CreateDoc"))
        )
          return fail("permission");
        if (this.docxDisposed) {
          this.docxImport$.next(null);
          return null;
        }
        this.docxImport$.next({ ...context, filename, status: "importing" });
        const body = new FormData();
        body.append("file", file, normalizedName);
        if (options?.password !== undefined) {
          body.append("password", options.password);
        }
        if (mode === "text_doc" && options?.folderId) {
          body.append("folderId", options.folderId);
        }
        const endpoint =
          mode === "text_doc"
            ? `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/text-doc`
            : `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/office`;
        const timeout = mode === "text_doc" ? 180_000 : 130_000;
        sent = true;
        const response = await server.scope.get(FetchService).fetch(endpoint, {
          method: "POST",
          body,
          credentials: "include",
          timeout,
          throwOnHttpError: false,
        });
        const payload: unknown = await response.json().catch(() => ({}));
        const value =
          payload && typeof payload === "object"
            ? (payload as Record<string, unknown>)
            : {};
        if (!response.ok) {
          return fail(this.mapOfficeImportError(response.status, value.code));
        }
        this.pendingOfficePasswordRetry = null;
        if (mode === "text_doc") {
          return await this.finalizeCreatedTextDoc(
            context,
            filename,
            value,
            response.status,
            fail,
          );
        }
        return await this.finalizeCreatedOfficePage(
          context,
          filename,
          value,
          response.status,
          fail,
        );
      } catch {
        return fail(sent ? "unknown" : "unavailable");
      }
    })();
    this.docxRequest = request;
    void request.finally(() => {
      if (this.docxRequest === request) this.docxRequest = null;
    });
    return request;
  }

  private normalizeOfficeUploadFilename(
    file: { name?: string | null; type?: string | null },
    mode: OfficeImportMode,
  ): string | null {
    const trimmedName = (file.name ?? "").trim();
    const extPattern =
      mode === "text_doc"
        ? /\.(docx|docm|dotx|dotm|doc|odt|fodt|rtf)$/i
        : /\.(docx|doc|odt|fodt|rtf)$/i;
    if (extPattern.test(trimmedName)) {
      return trimmedName;
    }
    if (mode === "page" && /\.(docm|dotx|dotm)$/i.test(trimmedName)) {
      return null;
    }
    const mime = (file.type ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
    const ext =
      mime ===
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        ? ".docx"
        : mode === "text_doc" &&
            mime === "application/vnd.ms-word.document.macroenabled.12"
          ? ".docm"
          : mode === "text_doc" &&
              mime ===
                "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
            ? ".dotx"
            : mode === "text_doc" &&
                mime === "application/vnd.ms-word.template.macroenabled.12"
              ? ".dotm"
              : mime === "application/msword"
                ? ".doc"
                : mime === "application/vnd.oasis.opendocument.text"
                  ? ".odt"
                  : mime === "application/vnd.oasis.opendocument.text-flat-xml"
                    ? ".fodt"
                    : mime === "application/rtf" || mime === "text/rtf"
                      ? ".rtf"
                      : null;
    if (!ext) return null;
    const base = trimmedName.replace(/\.+$/, "") || "document";
    return `${base}${ext}`;
  }

  private mapOfficeImportError(
    status: number,
    code: unknown,
  ): DocxImportErrorReason {
    if (status === 401 || status === 403) return "permission";
    if (
      status === 413 ||
      status === 507 ||
      code === "text_doc_too_large" ||
      code === "docx_too_large" ||
      code === "payload_too_large" ||
      code === "quota_exceeded"
    ) {
      return "size";
    }
    if (code === "password_required") return "password_required";
    if (code === "invalid_password") return "invalid_password";
    if (code === "mime_policy_blocked") return "policy";
    if (
      code === "empty_docx" ||
      code === "empty_office" ||
      code === "empty_text_doc"
    ) {
      return "empty";
    }
    if (
      code === "materialize_failed" ||
      code === "conversion_failed" ||
      code === "import_failed"
    ) {
      return "conversion";
    }
    if (
      status === 408 ||
      code === "upload_timeout" ||
      code === "invalid_folder" ||
      status === 404 ||
      status === 429 ||
      code === "import_busy"
    ) {
      return "unavailable";
    }
    if (
      code === "invalid_document" ||
      code === "invalid_workspace" ||
      code === "invalid_blob_key" ||
      code === "invalid_request"
    ) {
      return "conversion";
    }
    if (status === 422 || status === 400) return "format";
    return "unknown";
  }

  /**
   * Finalize a server-created native `TextDocument` without opening or
   * bootstrapping a Virgultum Page store for its document ID.
   */
  private async finalizeCreatedTextDoc(
    context: {
      attemptId: string;
      workspaceId: string;
      workspaceName: string;
      origin: string;
      mode: OfficeImportMode;
    },
    filename: string,
    value: Record<string, unknown>,
    status: number,
    fail: (reason: DocxImportErrorReason) => DocxImportAttempt,
  ): Promise<DocxImportAttempt> {
    if (
      status !== 201 ||
      typeof value.id !== "string" ||
      !value.id ||
      typeof value.title !== "string"
    ) {
      return fail("unknown");
    }
    this.store.markLocalEditorKindCreated?.(value.id, "text_document");
    let ready = false;
    if (!this.docxDisposed) {
      const release = this.store.addPriorityLoad(value.id, 10);
      try {
        const signal = AbortSignal.any([
          this.templateAbort.signal,
          AbortSignal.timeout(30_000),
        ]);
        await this.list
          .doc$(value.id)
          .waitFor((record) => Boolean(record), signal);
        if (this.docxDisposed) throw new Error("Disposed");
        ready = true;
      } catch {
        logger.warn(
          "Text document committed but root membership synchronization is incomplete",
        );
      } finally {
        release();
      }
    }
    const result: DocxImportAttempt = {
      ...context,
      filename,
      status: "complete",
      id: value.id,
      title: value.title,
      warnings: [],
      ready,
      detached: this.docxDisposed,
    };
    this.docxImport$.next(result);
    return result;
  }

  private async finalizeCreatedOfficePage(
    context: {
      attemptId: string;
      workspaceId: string;
      workspaceName: string;
      origin: string;
      mode: OfficeImportMode;
    },
    filename: string,
    value: Record<string, unknown>,
    status: number,
    fail: (reason: DocxImportErrorReason) => DocxImportAttempt,
  ): Promise<DocxImportAttempt> {
    if (
      status !== 201 ||
      typeof value.id !== "string" ||
      !value.id ||
      typeof value.title !== "string" ||
      !Array.isArray(value.warnings)
    ) {
      return fail("unknown");
    }
    const warnings = value.warnings.filter(
      (warning): warning is ConversionWarning =>
        Boolean(warning) &&
        typeof warning === "object" &&
        typeof (warning as { code?: unknown }).code === "string" &&
        Number.isSafeInteger((warning as { count?: unknown }).count) &&
        (warning as { count: number }).count > 0,
    );
    let ready = false;
    if (!this.docxDisposed) {
      const release = this.store.addPriorityLoad(value.id, 10);
      let ref: ReturnType<DocsService["open"]> = null;
      let stage = "membership";
      try {
        const signal = AbortSignal.any([
          this.templateAbort.signal,
          AbortSignal.timeout(30_000),
        ]);
        await this.list
          .doc$(value.id)
          .waitFor((record) => Boolean(record), signal);
        if (this.docxDisposed) throw new Error("Disposed");
        // Remote membership cannot settle until a frontend has connected
        // the leaf. Load it through the read-only host, without initializing
        // or saving a client-created page while waiting for the server.
        ref = this.open(value.id, { readonly: true });
        if (!ref) throw new Error("Imported document is not available");
        stage = "leaf";
        await ref.doc.waitForSyncReady(signal);
        stage = "lifecycle";
        await this.store.waitForCreateAcknowledgement(value.id, signal);
        if (this.docxDisposed) throw new Error("Disposed");
        ready = true;
      } catch {
        logger.warn(
          "Office page committed but client synchronization is incomplete",
          { stage },
        );
        // Creation is known, even if this original workspace left or its
        // sync stalled. Never resubmit the POST to repair presentation.
      } finally {
        ref?.release();
        release();
      }
    }
    const result: DocxImportAttempt = {
      ...context,
      filename,
      status: "complete",
      id: value.id,
      title: value.title,
      warnings,
      ready,
      detached: this.docxDisposed,
    };
    this.docxImport$.next(result);
    return result;
  }

  /** Extract pre-partitioned portable blocks for insertion into an open Page
   * without creating a separate workspace Page. */
  async importOfficeBlocks({
    file,
    targetDocId,
    password,
    signal,
  }: {
    file: File;
    targetDocId: string;
    password?: string;
    signal?: AbortSignal;
  }): Promise<OfficeBlocksImportResult> {
    const workspace = this.framework.get(WorkspaceService).workspace;
    const server = this.framework.get(WorkspaceServerService).server;
    if (workspace.flavour === "local" || !server || !navigator.onLine) {
      return { ok: false, reason: "unavailable" };
    }
    const normalizedName = this.normalizeOfficeUploadFilename(file, "page");
    if (!normalizedName) {
      return { ok: false, reason: "format" };
    }
    // Always append `targetDocId` before `file` so the server can authorize
    // `DocAction::Update` before buffering the uploaded document payload.
    const body = new FormData();
    body.append("targetDocId", targetDocId);
    body.append("file", file, normalizedName);
    if (password) body.append("password", password);
    try {
      const response = await server.scope
        .get(FetchService)
        .fetch(
          `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/office/blocks`,
          {
            method: "POST",
            body,
            credentials: "include",
            timeout: 130_000,
            throwOnHttpError: false,
            ...(signal ? { signal } : {}),
          },
        );
      const payload: unknown = await response.json().catch(() => ({}));
      const value =
        payload && typeof payload === "object"
          ? (payload as Record<string, unknown>)
          : {};
      if (!response.ok) {
        return {
          ok: false,
          reason: this.mapOfficeImportError(response.status, value.code),
        };
      }
      if (
        typeof value.title !== "string" ||
        !Array.isArray(value.contentRootIds) ||
        !Array.isArray(value.footnoteDefinitionIds) ||
        !Array.isArray(value.blocks) ||
        !Array.isArray(value.warnings)
      ) {
        return { ok: false, reason: "unknown" };
      }
      const warnings = value.warnings.filter(
        (warning): warning is ConversionWarning =>
          Boolean(warning) &&
          typeof warning === "object" &&
          typeof (warning as { code?: unknown }).code === "string" &&
          Number.isSafeInteger((warning as { count?: unknown }).count) &&
          (warning as { count: number }).count > 0,
      );
      return {
        ok: true,
        payload: {
          title: value.title,
          contentRootIds: value.contentRootIds as string[],
          footnoteDefinitionIds: value.footnoteDefinitionIds as string[],
          blocks:
            value.blocks as import("../../../editor/virgultum/doc-editor/office-block-insert").PortableSnapshotBlock[],
          warnings,
          bestEffort: value.bestEffort !== false,
        },
      };
    } catch {
      return { ok: false, reason: "unavailable" };
    }
  }

  /**
   * Promote or convert an already-stored workspace attachment blob into a new
   * document, reusing the single workspace-owned import status surface.
   * Defaults to native `Textdokument` (`mode: "text_doc"`,
   * `/docs/import/text-doc/from-blob`) without mounting a Virgultum Page store;
   * explicit `mode: "page"` converts into a Myoxus Page via
   * `/docs/import/office/from-blob`.
   */
  convertBlobToDoc({
    blobKey,
    filename,
    origin,
    password,
    mode = "text_doc",
    declaredMime,
    sourceDocId,
  }: {
    blobKey: string;
    filename: string;
    origin: string;
    password?: string;
    mode?: OfficeImportMode;
    declaredMime?: string;
    sourceDocId?: string;
  }) {
    if (this.docxRequest) return this.docxRequest;
    const previous = this.docxImport$.value;
    if (previous?.status === "error" && previous.reason === "unknown")
      return Promise.resolve(previous);
    this.pendingOfficePasswordRetry = null;
    const workspace = this.framework.get(WorkspaceService).workspace;
    const server = this.framework.get(WorkspaceServerService).server;
    const context = {
      attemptId: nanoid(),
      workspaceId: workspace.id,
      workspaceName: workspace.name$.value ?? "",
      origin,
      mode,
    };
    // Publish the live attempt synchronously before any async permission await
    // so immediate `showDocxImportNotification()` callers bind to this attempt
    // on both initial conversion and encrypted-blob password retries.
    this.docxImport$.next({ ...context, filename, status: "importing" });
    const request = (async (): Promise<DocxImportAttempt | null> => {
      let sent = false;
      const fail = (reason: DocxImportErrorReason) => {
        const retryable =
          (reason === "password_required" || reason === "invalid_password") &&
          !this.docxDisposed;
        this.pendingOfficePasswordRetry = retryable
          ? {
              attemptId: context.attemptId,
              kind: "blob",
              blobKey,
              filename,
              origin,
              mode,
              ...(declaredMime ? { declaredMime } : {}),
              ...(sourceDocId ? { sourceDocId } : {}),
            }
          : null;
        const result: DocxImportAttempt = {
          ...context,
          filename,
          status: "error",
          reason,
          ...(retryable ? { canRetryWithPassword: true } : {}),
        };
        this.docxImport$.next(result);
        return result;
      };
      try {
        if (workspace.flavour === "local" || !server || !navigator.onLine)
          return fail("unavailable");
        const normalizedName = this.normalizeOfficeUploadFilename(
          { name: filename, type: declaredMime },
          mode,
        );
        if (!normalizedName) return fail("format");
        if (
          !(await this.framework.get(GuardService).can("Workspace_CreateDoc"))
        )
          return fail("permission");
        if (this.docxDisposed) {
          this.docxImport$.next(null);
          return null;
        }
        const endpoint =
          mode === "text_doc"
            ? `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/text-doc/from-blob`
            : `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/office/from-blob`;
        const timeout = mode === "text_doc" ? 180_000 : 130_000;
        const bodyPayload =
          mode === "text_doc"
            ? {
                blobKey,
                filename: normalizedName,
                ...(declaredMime ? { declaredMime } : {}),
                ...(password !== undefined ? { password } : {}),
                ...(sourceDocId ? { sourceDocId } : {}),
              }
            : {
                blobKey,
                filename: normalizedName,
                ...(password !== undefined ? { password } : {}),
              };
        sent = true;
        const response = await server.scope.get(FetchService).fetch(endpoint, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(bodyPayload),
          credentials: "include",
          timeout,
          throwOnHttpError: false,
        });
        const payload: unknown = await response.json().catch(() => ({}));
        const value =
          payload && typeof payload === "object"
            ? (payload as Record<string, unknown>)
            : {};
        if (!response.ok) {
          return fail(this.mapOfficeImportError(response.status, value.code));
        }
        this.pendingOfficePasswordRetry = null;
        if (mode === "text_doc") {
          return await this.finalizeCreatedTextDoc(
            context,
            filename,
            value,
            response.status,
            fail,
          );
        }
        return await this.finalizeCreatedOfficePage(
          context,
          filename,
          value,
          response.status,
          fail,
        );
      } catch {
        return fail(sent ? "unknown" : "unavailable");
      }
    })();
    this.docxRequest = request;
    void request.finally(() => {
      if (this.docxRequest === request) this.docxRequest = null;
    });
    return request;
  }

  /** Re-arm an already-diagnosed password-protected Office file attempt
   * without re-uploading when a multi-file batch ran another Word import after it. */
  restorePendingOfficePasswordRetry({
    file,
    origin,
    mode = "text_doc",
    folderId,
    onPasswordRetryComplete,
  }: {
    file: File;
    origin: string;
    mode?: OfficeImportMode;
    folderId?: string;
    onPasswordRetryComplete?: (docId: string) => void;
  }): boolean {
    if (this.docxDisposed || this.docxRequest) {
      return false;
    }
    const current = this.docxImport$.value;
    if (current?.status === "error" && current.reason === "unknown") {
      return false;
    }
    const workspace = this.framework.get(WorkspaceService).workspace;
    const attemptId = nanoid();
    this.pendingOfficePasswordRetry = {
      attemptId,
      kind: "file",
      file,
      origin,
      mode,
      folderId,
      onPasswordRetryComplete,
    };
    this.docxImport$.next({
      attemptId,
      workspaceId: workspace.id,
      workspaceName: workspace.name$.value ?? "",
      origin,
      filename: file.name,
      mode,
      status: "error",
      reason: "password_required",
      canRetryWithPassword: true,
    });
    return true;
  }

  /** Re-submit the currently active password-gated Office file or blob attempt
   * with an ephemeral password string without keeping the password in state. */
  retryOfficeImportWithPassword(
    attemptId: string,
    password: string,
  ): Promise<DocxImportAttempt | null> {
    const pending = this.pendingOfficePasswordRetry;
    if (!pending || pending.attemptId !== attemptId || this.docxRequest) {
      return Promise.resolve(this.docxImport$.value);
    }
    this.pendingOfficePasswordRetry = null;
    if (pending.kind === "file") {
      const onComplete = pending.onPasswordRetryComplete;
      return this.importDocx(async () => pending.file, pending.origin, {
        password,
        mode: pending.mode,
        folderId: pending.folderId,
        onPasswordRetryComplete: onComplete,
      }).then((result) => {
        if (result?.status === "complete" && !result.detached) {
          onComplete?.(result.id);
        }
        return result;
      });
    }
    return this.convertBlobToDoc({
      blobKey: pending.blobKey,
      filename: pending.filename,
      origin: pending.origin,
      password,
      mode: pending.mode,
      declaredMime: pending.declaredMime,
      sourceDocId: pending.sourceDocId,
    });
  }

  dismissDocxImportResult(attemptId: string) {
    if (this.pendingOfficePasswordRetry?.attemptId === attemptId) {
      this.pendingOfficePasswordRetry = null;
    }
    const state = this.docxImport$.value;
    if (
      state?.attemptId === attemptId &&
      (state.status === "complete" || state.status === "error")
    )
      this.docxImport$.next(null);
  }

  /** One workspace-owned picker/request lifetime for PowerPoint imports
   * (`.pptx`, `.potx`, `.ppsx`, `.ppt`, `.pot`, `.pps`). Mirrors `importDocx`,
   * commits to `/docs/import/pptx`, and marks the created document's primary
   * mode as `edgeless`. */
  importPptx(
    select: () => Promise<File | undefined>,
    origin: string,
    options?: { folderId?: string },
  ) {
    if (this.pptxRequest) return this.pptxRequest;
    const previous = this.pptxImport$.value;
    if (previous?.status === "error" && previous.reason === "unknown")
      return Promise.resolve(previous);
    const workspace = this.framework.get(WorkspaceService).workspace;
    const server = this.framework.get(WorkspaceServerService).server;
    const context = {
      attemptId: nanoid(),
      workspaceId: workspace.id,
      workspaceName: workspace.name$.value ?? "",
      origin,
    };
    this.pptxImport$.next({ ...context, status: "selecting" });
    const request = (async (): Promise<PptxImportAttempt | null> => {
      let filename: string | undefined;
      let sent = false;
      const fail = (reason: PptxImportErrorReason) => {
        const result: PptxImportAttempt = {
          ...context,
          filename,
          status: "error",
          reason,
        };
        this.pptxImport$.next(result);
        return result;
      };
      try {
        if (workspace.flavour === "local" || !server || !navigator.onLine)
          return fail("unavailable");
        let file: File | undefined;
        try {
          file = await select();
        } catch (error) {
          if (error instanceof Error && error.name === "AbortError") {
            this.pptxImport$.next(null);
            return null;
          }
          throw error;
        }
        if (this.docxDisposed) {
          this.pptxImport$.next(null);
          return null;
        }
        if (!file) {
          this.pptxImport$.next(null);
          return null;
        }
        filename = file.name;
        if (!isSupportedPresentationFile({ name: file.name, type: file.type }))
          return fail("format");
        if (
          !(await this.framework.get(GuardService).can("Workspace_CreateDoc"))
        )
          return fail("permission");
        if (this.docxDisposed) {
          this.pptxImport$.next(null);
          return null;
        }
        this.pptxImport$.next({ ...context, filename, status: "importing" });
        const body = new FormData();
        body.append(
          "file",
          file,
          normalizePresentationFilename(file.name, file.type),
        );
        if (options?.folderId) {
          body.append("folderId", options.folderId);
        }
        sent = true;
        const response = await server.scope
          .get(FetchService)
          .fetch(
            `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/pptx`,
            {
              method: "POST",
              body,
              credentials: "include",
              timeout: 130_000,
              throwOnHttpError: false,
            },
          );
        const payload: unknown = await response.json().catch(() => ({}));
        const value =
          payload && typeof payload === "object"
            ? (payload as Record<string, unknown>)
            : {};
        if (!response.ok) {
          return fail(this.mapPptxImportError(response.status, value.code));
        }
        return await this.finalizeCreatedPptx(
          context,
          filename,
          value,
          response.status,
          fail,
        );
      } catch {
        return fail(sent ? "unknown" : "unavailable");
      }
    })();
    this.pptxRequest = request;
    void request.finally(() => {
      if (this.pptxRequest === request) this.pptxRequest = null;
    });
    return request;
  }

  /** Convert an already-stored workspace PowerPoint attachment blob into a new
   * editable Edgeless presentation without modifying the attachment blob. */
  convertPptxBlobToDoc({
    blobKey,
    filename,
    origin,
  }: {
    blobKey: string;
    filename: string;
    origin: string;
  }) {
    if (this.pptxRequest) return this.pptxRequest;
    const previous = this.pptxImport$.value;
    if (previous?.status === "error" && previous.reason === "unknown")
      return Promise.resolve(previous);
    const workspace = this.framework.get(WorkspaceService).workspace;
    const server = this.framework.get(WorkspaceServerService).server;
    const context = {
      attemptId: nanoid(),
      workspaceId: workspace.id,
      workspaceName: workspace.name$.value ?? "",
      origin,
    };
    this.pptxImport$.next({ ...context, filename, status: "importing" });
    const request = (async (): Promise<PptxImportAttempt | null> => {
      let sent = false;
      const fail = (reason: PptxImportErrorReason) => {
        const result: PptxImportAttempt = {
          ...context,
          filename,
          status: "error",
          reason,
        };
        this.pptxImport$.next(result);
        return result;
      };
      try {
        if (workspace.flavour === "local" || !server || !navigator.onLine)
          return fail("unavailable");
        if (
          !(await this.framework.get(GuardService).can("Workspace_CreateDoc"))
        )
          return fail("permission");
        if (this.docxDisposed) {
          this.pptxImport$.next(null);
          return null;
        }
        sent = true;
        const response = await server.scope
          .get(FetchService)
          .fetch(
            `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/pptx/from-blob`,
            {
              method: "POST",
              headers: { "content-type": "application/json" },
              body: JSON.stringify({ blobKey, filename }),
              credentials: "include",
              timeout: 130_000,
              throwOnHttpError: false,
            },
          );
        const payload: unknown = await response.json().catch(() => ({}));
        const value =
          payload && typeof payload === "object"
            ? (payload as Record<string, unknown>)
            : {};
        if (!response.ok) {
          return fail(this.mapPptxImportError(response.status, value.code));
        }
        return await this.finalizeCreatedPptx(
          context,
          filename,
          value,
          response.status,
          fail,
        );
      } catch {
        return fail(sent ? "unknown" : "unavailable");
      }
    })();
    this.pptxRequest = request;
    void request.finally(() => {
      if (this.pptxRequest === request) this.pptxRequest = null;
    });
    return request;
  }

  private async finalizeCreatedPptx(
    context: {
      attemptId: string;
      workspaceId: string;
      workspaceName: string;
      origin: string;
    },
    filename: string,
    value: Record<string, unknown>,
    status: number,
    fail: (reason: PptxImportErrorReason) => PptxImportAttempt,
  ): Promise<PptxImportAttempt> {
    if (
      status !== 201 ||
      typeof value.id !== "string" ||
      !value.id ||
      typeof value.title !== "string" ||
      !Array.isArray(value.warnings)
    ) {
      return fail("unknown");
    }
    const slideCount =
      typeof value.slideCount === "number" &&
      Number.isSafeInteger(value.slideCount) &&
      value.slideCount >= 0
        ? value.slideCount
        : 0;
    const bestEffort =
      typeof value.bestEffort === "boolean" ? value.bestEffort : true;
    const warnings = value.warnings.filter(
      (warning): warning is ConversionWarning =>
        Boolean(warning) &&
        typeof warning === "object" &&
        typeof (warning as { code?: unknown }).code === "string" &&
        Number.isSafeInteger((warning as { count?: unknown }).count) &&
        (warning as { count: number }).count > 0,
    );
    let ready = false;
    if (!this.docxDisposed) {
      const release = this.store.addPriorityLoad(value.id, 10);
      let ref: ReturnType<DocsService["open"]> = null;
      let stage = "membership";
      try {
        const signal = AbortSignal.any([
          this.templateAbort.signal,
          AbortSignal.timeout(30_000),
        ]);
        const record = await this.list
          .doc$(value.id)
          .waitFor((r) => Boolean(r), signal);
        if (this.docxDisposed) throw new Error("Disposed");
        ref = this.open(value.id, { readonly: true });
        if (!ref) throw new Error("Imported presentation is not available");
        stage = "leaf";
        await ref.doc.waitForSyncReady(signal);
        stage = "lifecycle";
        await this.store.waitForCreateAcknowledgement(value.id, signal);
        if (this.docxDisposed) throw new Error("Disposed");
        void record?.setPrimaryMode("presentation");
        ready = true;
      } catch {
        logger.warn(
          "Presentation committed but client synchronization is incomplete",
          { stage },
        );
      } finally {
        ref?.release();
        release();
      }
    }
    const result: PptxImportAttempt = {
      ...context,
      filename,
      status: "complete",
      id: value.id,
      title: value.title,
      slideCount,
      warnings,
      bestEffort,
      ready,
      detached: this.docxDisposed,
    };
    this.pptxImport$.next(result);
    return result;
  }

  /** Fetch a bounded, zero-mutation structured preview for a stored `.eml` or
   * `.msg` workspace attachment blob (`POST /docs/email-preview`). */
  async previewEmailAttachment({
    blobKey,
    filename,
    docId,
    signal,
  }: {
    blobKey: string;
    filename: string;
    docId?: string;
    signal?: AbortSignal;
  }): Promise<EmailPreviewOutcome> {
    const workspace = this.framework.get(WorkspaceService).workspace;
    const server = this.framework.get(WorkspaceServerService).server;
    if (workspace.flavour === "local" || !server || !navigator.onLine) {
      return { status: "offline" };
    }
    try {
      const response = await server.scope
        .get(FetchService)
        .fetch(
          `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/email-preview`,
          {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({
              blobKey,
              filename,
              ...(docId ? { docId } : {}),
            }),
            credentials: "include",
            timeout: 35_000,
            throwOnHttpError: false,
            signal,
          },
        );
      if (signal?.aborted) return { status: "unreadable" };
      const payload: unknown = await response.json().catch(() => ({}));
      if (signal?.aborted) return { status: "unreadable" };
      if (!response.ok) {
        const code =
          payload && typeof payload === "object"
            ? (payload as Record<string, unknown>).code
            : undefined;
        if (code === "empty_email") {
          return { status: "empty" };
        }
        return { status: "unreadable" };
      }
      if (!isEmailPreviewDocument(payload)) {
        return { status: "unreadable" };
      }
      return { status: "ready", document: payload };
    } catch {
      return { status: "unreadable" };
    }
  }

  /** Upload and import a local `.eml` or `.msg` file as a workspace e-mail
   * document (`POST /docs/import/email`), optionally placing it atomically
   * into `options.folderId`. */
  async importEmail(
    file: File,
    options?: {
      folderId?: string;
      mode?: EmailImportMode;
      signal?: AbortSignal;
    },
  ): Promise<EmailImportOutcome> {
    const workspace = this.framework.get(WorkspaceService).workspace;
    const server = this.framework.get(WorkspaceServerService).server;
    if (
      this.docxDisposed ||
      options?.signal?.aborted ||
      workspace.flavour === "local" ||
      !server ||
      !navigator.onLine
    ) {
      return { status: "error", reason: "unavailable" };
    }
    if (!isSupportedEmailFile({ name: file.name, type: file.type })) {
      return { status: "error", reason: "format" };
    }
    if (file.size === 0) {
      return { status: "error", reason: "empty" };
    }
    if (file.size > MAX_EMAIL_UPLOAD_BYTES) {
      return { status: "error", reason: "size" };
    }
    const normalizedFilename = normalizeEmailFilename(file.name, file.type);
    const folderId = options?.folderId?.trim() || undefined;
    let sent = false;
    try {
      const guard = this.framework.get(GuardService);
      if (!(await guard.can("Workspace_CreateDoc"))) {
        return { status: "error", reason: "permission" };
      }
      if (folderId && !(await guard.can("Workspace_Properties_Update"))) {
        return { status: "error", reason: "permission" };
      }
      if (this.docxDisposed || options?.signal?.aborted) {
        return { status: "error", reason: "unavailable" };
      }
      const formData = new FormData();
      formData.append("file", file, normalizedFilename);
      if (folderId) {
        formData.append("folderId", folderId);
      }
      if (options?.mode) {
        formData.append("mode", options.mode);
      }
      sent = true;
      const response = await server.scope
        .get(FetchService)
        .fetch(
          `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/email`,
          {
            method: "POST",
            body: formData,
            credentials: "include",
            timeout: 130_000,
            throwOnHttpError: false,
            signal: options?.signal,
          },
        );
      const payload: unknown = await response.json().catch(() => ({}));
      const value =
        payload && typeof payload === "object"
          ? (payload as Record<string, unknown>)
          : {};
      if (!response.ok) {
        return {
          status: "error",
          reason: this.mapEmailImportError(response.status, value.code),
        };
      }
      return await this.finalizeCreatedEmail(
        workspace.id,
        value,
        response.status,
        options?.signal,
        normalizedFilename,
      );
    } catch {
      return { status: "error", reason: sent ? "unknown" : "unavailable" };
    }
  }

  /** Convert an already-stored workspace `.eml` or `.msg` attachment blob into
   * a new editable document (`POST /docs/import/email/from-blob`) without
   * duplicating the original blob. */
  async importEmailFromBlob({
    blobKey,
    filename,
    folderId,
    mode,
    docId,
    signal,
  }: {
    blobKey: string;
    filename: string;
    folderId?: string;
    mode?: EmailImportMode;
    docId?: string;
    signal?: AbortSignal;
  }): Promise<EmailImportOutcome> {
    const workspace = this.framework.get(WorkspaceService).workspace;
    const server = this.framework.get(WorkspaceServerService).server;
    if (
      this.docxDisposed ||
      signal?.aborted ||
      workspace.flavour === "local" ||
      !server ||
      !navigator.onLine
    ) {
      return { status: "error", reason: "unavailable" };
    }
    const trimmedFolderId = folderId?.trim() || undefined;
    let sent = false;
    try {
      const guard = this.framework.get(GuardService);
      if (!(await guard.can("Workspace_CreateDoc"))) {
        return { status: "error", reason: "permission" };
      }
      if (
        trimmedFolderId &&
        !(await guard.can("Workspace_Properties_Update"))
      ) {
        return { status: "error", reason: "permission" };
      }
      if (this.docxDisposed || signal?.aborted) {
        return { status: "error", reason: "unavailable" };
      }
      sent = true;
      const response = await server.scope
        .get(FetchService)
        .fetch(
          `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/import/email/from-blob`,
          {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({
              blobKey,
              filename,
              ...(trimmedFolderId ? { folderId: trimmedFolderId } : {}),
              ...(mode ? { mode } : {}),
              ...(docId ? { docId } : {}),
            }),
            credentials: "include",
            timeout: 70_000,
            throwOnHttpError: false,
            signal,
          },
        );
      const payload: unknown = await response.json().catch(() => ({}));
      const value =
        payload && typeof payload === "object"
          ? (payload as Record<string, unknown>)
          : {};
      if (!response.ok) {
        return {
          status: "error",
          reason: this.mapEmailImportError(response.status, value.code),
        };
      }
      return await this.finalizeCreatedEmail(
        workspace.id,
        value,
        response.status,
        signal,
        filename,
      );
    } catch {
      return { status: "error", reason: sent ? "unknown" : "unavailable" };
    }
  }

  protected mapEmailImportError(
    status: number,
    code: unknown,
  ): EmailImportErrorReason {
    if (status === 413 || code === "email_too_large") return "size";
    if (status === 507 || code === "quota_exceeded") return "quota";
    if (status === 401 || status === 403 || code === "access_denied")
      return "permission";
    if (code === "invalid_format" || code === "invalid_upload") return "format";
    if (code === "empty_email") return "empty";
    if (code === "mime_policy_blocked") return "mime_policy";
    if (code === "invalid_folder") return "invalid_folder";
    if (code === "unreadable_email") return "unreadable";
    if (status === 504 || code === "import_outcome_unknown") return "unknown";
    if (
      status === 408 ||
      code === "upload_timeout" ||
      status === 503 ||
      status === 429
    ) {
      return "unavailable";
    }
    return "unknown";
  }

  protected async finalizeCreatedEmail(
    workspaceId: string,
    value: Record<string, unknown>,
    status: number,
    callerSignal?: AbortSignal,
    filename?: string,
  ): Promise<EmailImportOutcome> {
    if (
      status !== 201 ||
      typeof value.id !== "string" ||
      !value.id ||
      typeof value.title !== "string"
    ) {
      return { status: "error", reason: "unknown" };
    }
    const warnings = Array.isArray(value.warnings)
      ? value.warnings.filter(
          (warning): warning is ConversionWarning =>
            Boolean(warning) &&
            typeof warning === "object" &&
            typeof (warning as { code?: unknown }).code === "string" &&
            Number.isSafeInteger((warning as { count?: unknown }).count) &&
            (warning as { count: number }).count > 0,
        )
      : [];
    const skippedAttachments = Array.isArray(value.skippedAttachments)
      ? value.skippedAttachments.filter(
          (item): item is EmailSkippedAttachment =>
            Boolean(item) &&
            typeof item === "object" &&
            typeof (item as { filename?: unknown }).filename === "string" &&
            typeof (item as { mime?: unknown }).mime === "string" &&
            typeof (item as { reason?: unknown }).reason === "string",
        )
      : [];
    const attachmentsImported =
      typeof value.attachmentsImported === "number" &&
      Number.isSafeInteger(value.attachmentsImported) &&
      value.attachmentsImported >= 0
        ? value.attachmentsImported
        : 0;
    const attachmentsSkipped =
      typeof value.attachmentsSkipped === "number" &&
      Number.isSafeInteger(value.attachmentsSkipped) &&
      value.attachmentsSkipped >= 0
        ? value.attachmentsSkipped
        : skippedAttachments.length;
    const remoteImagesBlocked = value.remoteImagesBlocked === true;
    const remoteImagesBlockedCount =
      typeof value.remoteImagesBlockedCount === "number" &&
      Number.isSafeInteger(value.remoteImagesBlockedCount) &&
      value.remoteImagesBlockedCount >= 0
        ? value.remoteImagesBlockedCount
        : remoteImagesBlocked
          ? 1
          : 0;

    let ready = false;
    if (!this.docxDisposed) {
      const release = this.store.addPriorityLoad(value.id, 10);
      let ref: ReturnType<DocsService["open"]> = null;
      let stage = "membership";
      try {
        const signals: AbortSignal[] = [
          this.templateAbort.signal,
          AbortSignal.timeout(30_000),
        ];
        if (callerSignal) signals.push(callerSignal);
        const signal = AbortSignal.any(signals);
        await this.list.doc$(value.id).waitFor((r) => Boolean(r), signal);
        if (this.docxDisposed) throw new Error("Disposed");
        ref = this.open(value.id, { readonly: true });
        if (!ref) throw new Error("Imported e-mail page is not available");
        stage = "leaf";
        await ref.doc.waitForSyncReady(signal);
        stage = "lifecycle";
        await this.store.waitForCreateAcknowledgement(value.id, signal);
        if (this.docxDisposed) throw new Error("Disposed");
        ready = true;
      } catch {
        logger.warn(
          "E-mail committed but client synchronization is incomplete",
          { stage },
        );
      } finally {
        ref?.release();
        release();
      }
    }

    return {
      status: "complete",
      workspaceId,
      id: value.id,
      title: value.title,
      ...(filename ? { filename } : {}),
      warnings,
      attachmentsImported,
      attachmentsSkipped,
      skippedAttachments,
      remoteImagesBlocked,
      remoteImagesBlockedCount,
      ready,
    };
  }

  private mapPptxImportError(
    status: number,
    code: unknown,
  ): PptxImportErrorReason {
    if (status === 401 || status === 403) return "permission";
    if (status === 413 || status === 507 || code === "quota_exceeded")
      return "size";
    if (code === "encrypted_pptx") return "encrypted";
    if (code === "empty_pptx") return "empty";
    if (code === "invalid_folder") return "unavailable";
    if (status === 422 || status === 400) return "format";
    if (code === "conversion_failed") return "conversion";
    if (status === 404 || status === 429) return "unavailable";
    return "unknown";
  }

  dismissPptxImportResult(attemptId: string) {
    const state = this.pptxImport$.value;
    if (
      state?.attemptId === attemptId &&
      (state.status === "complete" || state.status === "error")
    )
      this.pptxImport$.next(null);
  }

  loaded(docId: string) {
    const exists = this.pool.get(docId);
    if (exists) {
      return { doc: exists.obj, release: exists.release };
    }
    return null;
  }

  /** Readonly hosts share the synced leaf while owning their Store and scope.
   * Opening one must not initialize the normal writable Store or its history.
   */
  open(docId: string, { readonly = false }: { readonly?: boolean } = {}) {
    const pool = readonly ? this.readonlyPool : this.pool;
    const docRecord = this.list.doc$(docId).value;
    if (!docRecord) {
      logger.warn("Doc record not found — workspace may still be syncing");
      return null;
    }
    const virgultumDoc = this.store.getVirgultumDoc(docId, {
      readonly,
      id: readonly ? READONLY_DOC_HOST_ID : docId,
    });
    if (!virgultumDoc) {
      logger.warn("Virgultum doc not found");
      return null;
    }

    const exists = pool.get(docId);
    if (exists) {
      return { doc: exists.obj, release: exists.release };
    }

    const docScope = this.framework.createScope(DocScope, {
      docId,
      virgultumDoc,
      record: docRecord,
    });

    try {
      virgultumDoc.load();
    } catch {
      logger.error("Failed to load doc", { reason: "load-failed" });
      if (readonly) {
        docScope.dispose();
        virgultumDoc.doc.removeStore({
          id: READONLY_DOC_HOST_ID,
          readonly: true,
        });
        virgultumDoc.dispose();
        return null;
      }
    }

    const doc = docScope.get(DocService).doc;

    doc.scope.emitEvent(DocInitialized, doc);

    const { obj, release } = pool.put(docId, doc);

    return { doc: obj, release };
  }

  /** Restore root metadata durably before revalidating this leaf's denied pull. */
  async restoreFromTrash(docId: string) {
    const record = this.list.doc$(docId).value;
    if (!record) return;
    const workspace = this.framework.get(WorkspaceService).workspace;
    await workspace.engine.doc.updateAndWaitForSaved(workspace.id, () =>
      record.restoreFromTrash(),
    );
    if (workspace.flavour !== "local") {
      // Local persistence alone cannot authorize a server pull of a trashed leaf.
      await workspace.engine.doc.waitForSynced(
        workspace.id,
        AbortSignal.timeout(30_000),
      );
      await workspace.engine.doc.retryDoc(docId);
    }
  }

  createDoc(options: DocCreateOptions = {}) {
    if (options.isTemplate && this.store.isServerBackedWorkspace()) {
      throw new Error(
        "Cloud templates cannot be created synchronously via createDoc({ isTemplate: true }); use createTemplateDoc() instead.",
      );
    }
    for (const middleware of this.docCreateMiddlewares) {
      options = middleware.beforeCreate
        ? middleware.beforeCreate(options)
        : options;
    }
    if (options.isTemplate && this.store.isServerBackedWorkspace()) {
      throw new Error(
        "Cloud templates cannot be created synchronously via createDoc({ isTemplate: true }); use createTemplateDoc() instead.",
      );
    }
    // Root metadata and the leaf page block must start with the same title.
    // Creating the root entry with an empty title would miss the initial leaf
    // mutation because title observation only starts when the editor mounts.
    const id = this.store.createDoc(options.id, options.title);
    const docStore = this.store.getVirgultumDoc(id);
    if (!docStore) {
      throw new Error("Failed to create doc");
    }
    if (options.skipInit !== true) {
      initDocFromProps(docStore, options.docProps, options);
    }
    const docRecord = this.list.doc$(id).value;
    if (!docRecord) {
      throw new Unreachable();
    }
    // Only persist non-default `primaryMode` during initial creation: both the
    // server and all client readers treat an unset presentation mode as `"page"`.
    // Skipping the redundant default write avoids an unnecessary
    // `setDocumentMetadata` mutation and full `documentMetadataIndex` refetch
    // on every blank document creation.
    if (options.primaryMode && options.primaryMode !== "page") {
      void docRecord.setPrimaryMode(options.primaryMode);
    }
    if (options.isTemplate) {
      void docRecord.setTemplateState(true);
    }
    for (const middleware of this.docCreateMiddlewares) {
      middleware.afterCreate?.(docRecord, options);
    }
    // `createDate` and `updatedDate` are already initialized in the single
    // atomic `rootYDoc` creation transaction inside `DocsStore.createDoc`.
    this.eventBus.emit(DocCreated, {
      doc: docRecord,
      docCreateOptions: options,
    });
    return docRecord;
  }

  recoverDocRegistration(id: string) {
    return this.store.recoverDocRegistration(id);
  }

  /**
   * Create an exclusive `systemDocKind = "overview"` document inside a
   * local-only Electron workspace (`flavour === "local"`).
   */
  createLocalOverviewDoc(title = ""): string {
    if (this.store.isServerBackedWorkspace()) {
      throw new Error(
        "Server-backed workspaces must create overview documents via createOverviewDocument mutation.",
      );
    }
    const id = this.store.createDoc(undefined, title, "overview");
    const docStore = this.store.getVirgultumDoc(id);
    if (!docStore) {
      throw new Error("Failed to create local overview doc");
    }
    initDocFromProps(docStore, undefined, { title });
    return id;
  }

  /**
   * Permanently remove local-only `overview` documents from a Local Electron
   * workspace (`flavour === "local"`).
   */
  deleteLocalOverviewDocs(docIds: readonly string[]): void {
    if (this.store.isServerBackedWorkspace()) {
      throw new Error(
        "Server-backed workspaces must delete overview documents via server mutations.",
      );
    }
    const unique = Array.from(new Set(docIds.filter(Boolean)));
    if (unique.length === 0) {
      return;
    }
    this.store.removeManyDocMeta(unique);
    const collection = this.store.getVirgultumCollection();
    for (const id of unique) {
      try {
        collection.removeDoc(id);
      } catch {
        // Ignore already-absent local doc storage.
      }
    }
  }

  /**
   * Create a document-backed template only after content and native attribution
   * have crossed the existing server acknowledgement boundary.
   *
   * The returned record is safe to publish to pickers or registry reports.
   * Failed attempts remain recoverable in trash and may be retried with a new
   * document identity.
   */
  async createTemplateDoc(
    options: TemplateDocCreateOptions & {
      classification?: TemplateSourceClassification;
      body?: DocSliceSnapshot;
    } = {},
    origin?: "custom",
  ) {
    const timeout = AbortSignal.timeout(30_000);
    const signal = AbortSignal.any([this.templateAbort.signal, timeout]);
    let record: ReturnType<DocsService["createDoc"]> | undefined;
    try {
      const { classification, body, ...creation } = options;
      record = await this.createAcknowledgedDoc(creation, signal, body);
      await waitForTemplateOperation(
        this.store.setDocTemplateStateSetting(
          record.id,
          true,
          signal,
          origin,
          classification,
        ),
        signal,
      );
      signal.throwIfAborted();
      return record;
    } catch (error) {
      if (record) {
        this.moveManyToTrash([record.id]);
      }
      throw error;
    }
  }

  /** Copy a frozen native source, retaining literal variables rather than
   * instantiating a working document or copying its Registry ownership. */
  async copyTemplateSource(sourceDocId: string) {
    const signal = AbortSignal.any([
      this.templateAbort.signal,
      AbortSignal.timeout(30_000),
    ]);
    const editorKind = await this.resolveAuthoritativeEditorKind(
      sourceDocId,
      signal,
    );
    if (editorKind === "text_document") {
      const sourceRecord = this.list.doc$(sourceDocId).value;
      const templates = this.framework.get(TemplateDocService);
      if (
        !sourceRecord ||
        sourceRecord.trash$.value ||
        !(await waitForTemplateOperation(
          templates.list.isTemplate(sourceDocId),
          signal,
        ))
      ) {
        throw new TemplateInstantiationError("source-unavailable");
      }
      const classification = await templates.resolveSourceMetadataForDoc(
        sourceDocId,
        signal,
      );
      const copyId = await this.duplicateTextDoc(sourceDocId, {
        title: getDuplicatedDocTitle(sourceRecord.title$.value),
        signal,
      });
      try {
        await waitForTemplateOperation(
          this.store.setDocTemplateStateSetting(
            copyId,
            true,
            signal,
            "custom",
            {
              category:
                classification.category === "building-blocks"
                  ? null
                  : classification.category,
              tags: classification.tags ?? [],
            },
          ),
          signal,
        );
        signal.throwIfAborted();
        const copyRecord = this.list.doc$(copyId).value;
        if (!copyRecord) {
          throw new TemplateInstantiationError("application-failed");
        }
        templates.invalidateTemplateSuggestions();
        return copyRecord;
      } catch (error) {
        this.moveManyToTrash([copyId]);
        throw error;
      }
    }
    if (editorKind !== "standard") {
      throw new TemplateInstantiationError("source-unavailable");
    }
    const ref = this.open(sourceDocId, { readonly: true });
    if (!ref) throw new TemplateInstantiationError("source-unavailable");
    try {
      await waitForTemplateOperation(ref.doc.waitForSyncReady(signal), signal);
      await this.store.waitForTemplateSourceSynced(sourceDocId, signal);
      if (!ref.doc.isTemplate$.value || ref.doc.trash$.value)
        throw new TemplateInstantiationError("source-unavailable");
      // Registry sources own their classification in the catalog, not in the
      // document's custom-source metadata.
      const classification = await this.framework
        .get(TemplateDocService)
        .resolveSourceMetadataForDoc(sourceDocId, signal);
      using transformer = this.createDocTransformer(false);
      const source = captureTemplateSource(ref, transformer);
      return await this.createTemplateDoc(
        {
          title: getDuplicatedDocTitle(source.sourceTitle),
          classification: {
            category: classification.category,
            tags: classification.tags ?? [],
          },
          body: source.body,
        },
        "custom",
      );
    } finally {
      ref.release();
    }
  }

  templateOriginValues$() {
    return this.store.watchTemplateOriginValues();
  }

  /** Wait for canonical registration before delivering an attachment. Failure
   * retains the document identity so native audio can retry its original target.
   * Builders can also require the folded root owner to be applied locally before
   * writing classification; worker sync alone does not certify that projection. */
  waitForCreateAcknowledgement(
    id: string,
    signal?: AbortSignal,
    canonicalRoot = false,
  ) {
    return canonicalRoot
      ? this.store.waitForCreateAcknowledgement(id, signal, true)
      : this.store.waitForCreateAcknowledgement(id, signal);
  }

  /** Complete cloud-leaf synchronization, not a local persistence ACK. Native
   * local callers must first use storage's captured-update save contract. */
  waitForDocSynced(id: string, signal?: AbortSignal) {
    return this.store.waitForDocSynced(id, signal);
  }

  /** Import committed native blocks into a new, uninitialized document only.
   * Registration metadata remains owned by the normal document lifecycle.
   * Guides stay ordinary pages; failed creation/attribution trashes only this copy.
   */
  async importNativeTemplateDoc(
    content: NativeTemplateContent,
    title: string,
    purpose: "template" | "guide",
  ) {
    const snapshot = content.kind === "snapshot" ? content : undefined;
    const captured = new YDoc();
    try {
      if (content.kind === "yjs") {
        applyUpdate(captured, content.bytes);
        const blocks = captured.getMap("blocks");
        const pages = [...blocks.values()].filter(
          (block) =>
            block instanceof YMap && block.get("sys:flavour") === "myoxus:page",
        );
        if (
          pages.length !== 1 ||
          [...captured.share.keys()].some((key) => key !== "blocks")
        ) {
          throw new Error(
            "A native document bundle must contain one page and no registration metadata",
          );
        }
      }
    } finally {
      captured.destroy();
    }
    const signal = AbortSignal.any([
      this.templateAbort.signal,
      AbortSignal.timeout(30_000),
    ]);
    let record: ReturnType<DocsService["createDoc"]> | undefined;
    try {
      record = this.createDoc({ title, skipInit: true });
      const store = this.store.getVirgultumDoc(record.id);
      if (!store || store.spaceDoc.getMap("blocks").size !== 0) {
        throw new Error("Native bundle import requires a new empty document");
      }
      if (snapshot) {
        const collection = this.store.getVirgultumCollection();
        for (const [key, blob] of snapshot.assets) {
          await waitForTemplateOperation(
            collection.blobSync.set(key, blob),
            signal,
          );
          if (
            this.store.templateWorkspaceContext.serverBacked &&
            (await waitForTemplateOperation(
              Promise.resolve(collection.blobSync.upload(key)),
              signal,
            )) !== true
          ) {
            throw new Error("Native template artwork could not be uploaded");
          }
        }
        using transformer = this.createDocTransformer(false);
        if (
          !(await transformer.snapshotToBlock(snapshot.snapshot.blocks, store))
        ) {
          throw new Error("Native template snapshot could not be imported");
        }
      } else if (content.kind === "yjs") {
        applyUpdate(store.spaceDoc, content.bytes);
      }
      if (!store.root) throw new Error("Native bundle page is unavailable");
      // A skipInit leaf may not yet be connected to the native storage engine.
      // Metadata availability alone cannot acknowledge its imported body.
      await waitForTemplateOperation(
        this.store.waitForDocSynced(record.id, signal),
        signal,
      );
      await waitForTemplateOperation(
        this.waitForCreateAcknowledgement(record.id, signal),
        signal,
      );
      if (purpose === "template") {
        await waitForTemplateOperation(
          this.store.setDocTemplateStateSetting(record.id, true, signal),
          signal,
        );
      }
      signal.throwIfAborted();
      return record;
    } catch (error) {
      if (record) this.moveManyToTrash([record.id]);
      throw error;
    }
  }

  /**
   * Materializes a fresh Edgeless presentation document from a pre-built Yjs
   * update and optional binary assets, ensuring blobs are uploaded and the
   * document reaches the normal server acknowledgement boundary before return.
   */
  async createPresentationDocFromYjsUpdate({
    title,
    update,
    assets = [],
    signal: callerSignal,
  }: {
    title: string;
    update: Uint8Array;
    assets?: ReadonlyArray<{ key: string; blob: Blob }>;
    signal?: AbortSignal;
  }) {
    const signal = AbortSignal.any([
      this.templateAbort.signal,
      AbortSignal.timeout(30_000),
      ...(callerSignal ? [callerSignal] : []),
    ]);
    let record: ReturnType<DocsService["createDoc"]> | undefined;
    try {
      record = this.createDoc({
        title,
        primaryMode: "presentation",
        skipInit: true,
      });
      const store = this.store.getVirgultumDoc(record.id);
      if (!store || store.spaceDoc.getMap("blocks").size !== 0) {
        throw new Error(
          "Presentation template instantiation requires a new empty document",
        );
      }
      if (assets.length > 0) {
        const collection = this.store.getVirgultumCollection();
        for (const asset of assets) {
          await waitForTemplateOperation(
            collection.blobSync.set(asset.key, asset.blob),
            signal,
          );
          if (
            this.store.templateWorkspaceContext.serverBacked &&
            (await waitForTemplateOperation(
              Promise.resolve(collection.blobSync.upload(asset.key)),
              signal,
            )) !== true
          ) {
            throw new Error(
              "Presentation template artwork could not be uploaded",
            );
          }
        }
      }
      applyUpdate(store.spaceDoc, update);
      if (!store.root) {
        throw new Error("Presentation document root page is unavailable");
      }
      await waitForTemplateOperation(
        this.store.waitForDocSynced(record.id, signal),
        signal,
      );
      await waitForTemplateOperation(
        this.waitForCreateAcknowledgement(record.id, signal),
        signal,
      );
      signal.throwIfAborted();
      return record;
    } catch (error) {
      if (record) this.moveManyToTrash([record.id]);
      throw error;
    }
  }

  /** Registration still uses the normal document lifecycle. Builders may retain
   * a failed target; default/template callers keep their existing rollback. */
  async createProvisionedDoc(
    options: TemplateDocCreateOptions = {},
    recovery?: { retainOnFailure: true },
  ) {
    const timeout = AbortSignal.timeout(30_000);
    const signal = AbortSignal.any([this.templateAbort.signal, timeout]);
    const id = recovery ? (options.id ?? nanoid()) : undefined;
    try {
      return await this.createAcknowledgedDoc(
        recovery ? { ...options, id } : options,
        signal,
        undefined,
        Boolean(recovery),
      );
    } catch (error) {
      // createDoc/onStoreLoad can fail before returning a DocRecord. Reserve
      // identity outside that call so those failures retain the same target too.
      if (id) throw new DocProvisioningError(id);
      throw error;
    }
  }

  private async createAcknowledgedDoc(
    options: TemplateDocCreateOptions,
    signal: AbortSignal,
    body?: DocSliceSnapshot,
    retainOnFailure = false,
  ) {
    const record = this.createDoc(options);
    try {
      if (body) {
        const doc = this.store.getVirgultumDoc(record.id);
        if (!doc?.root)
          throw new TemplateInstantiationError("application-failed");
        using transformer = this.createDocTransformer();
        const prepared = await waitForTemplateOperation(
          transformer.prepareSlice(structuredClone(body), doc, doc.root.id),
          signal,
        );
        signal.throwIfAborted();
        const includesSurface = body.content.some(
          (block) => block.flavour === "myoxus:surface",
        );
        for (const child of doc.root.children.filter(
          (child) => includesSurface || child.flavour !== "myoxus:surface",
        ))
          doc.deleteBlock(child);
        transformer.commitPreparedSlice(
          prepared,
          doc,
          doc.root.id,
          doc.root.children.length,
          (write) => write(),
        );
      }
      await waitForTemplateOperation(
        this.store.waitForCreateAcknowledgement(record.id, signal),
        signal,
      );
      if (retainOnFailure)
        await this.store.waitForCreateAcknowledgement(record.id, signal, true);
      if (body) await this.store.waitForDocSynced(record.id, signal);
      signal.throwIfAborted();
      return record;
    } catch (error) {
      if (!retainOnFailure) this.moveManyToTrash([record.id]);
      throw error;
    }
  }

  async addLinkedDoc(targetDocId: string, linkedDocId: string) {
    const kind = await this.resolveAuthoritativeEditorKind(
      targetDocId,
      AbortSignal.timeout(30_000),
    );
    if (kind !== "standard") {
      throw new Error(
        "Linked documents can only be inserted into standard pages",
      );
    }
    const ref = this.open(targetDocId);
    if (!ref) throw new Error("Doc record not found");
    const { doc, release } = ref;
    const disposePriorityLoad = doc.addPriorityLoad(10);
    await doc.waitForSyncReady();
    disposePriorityLoad();
    const text = new Text([
      {
        insert: " ",
        attributes: {
          reference: {
            type: "LinkedPage",
            pageId: linkedDocId,
          },
        },
      },
    ] as DeltaInsert<MyoxusTextAttributes>[]);
    const [frame] = doc.virgultumDoc.getBlocksByFlavour("myoxus:note");
    frame &&
      doc.virgultumDoc.addBlock(
        "myoxus:paragraph" as never, // TODO(eyhn): fix type
        { text },
        frame.id,
      );
    release();
  }

  changeDocTitle(docId: string, newTitle: string): Promise<void> {
    const generation = this.store.beginDocTitleIntent(docId, newTitle);
    return this.commitDocTitle(docId, newTitle, generation);
  }

  beginDocTitleIntent(docId: string, newTitle: string) {
    return this.store.beginDocTitleIntent(docId, newTitle);
  }

  commitDocTitleIntent(docId: string, newTitle: string, generation: number) {
    return this.commitDocTitle(docId, newTitle, generation);
  }

  async acknowledgeInlineDocTitle(
    docId: string,
    title: string,
    generation: number,
  ) {
    if (!this.store.isCurrentDocTitleIntent(docId, generation)) return;
    try {
      // Local workspaces have no server projection to update their catalog title.
      // The leaf already contains this edit; acknowledge its root metadata only.
      if (!this.store.isServerBackedWorkspace()) {
        this.store.setDocMeta(docId, { title });
      }
      await this.store.waitForDocSynced(docId);
    } catch (error) {
      this.store.failDocTitleIntent(docId, generation);
      throw error;
    }
  }

  private async commitDocTitle(
    docId: string,
    newTitle: string,
    generation: number,
  ) {
    let editorKind: ResolvedDocEditorKind | null;
    try {
      editorKind = await this.resolveAuthoritativeEditorKind(
        docId,
        AbortSignal.timeout(30_000),
      );
    } catch (error) {
      this.store.failDocTitleIntent(docId, generation);
      throw error;
    }
    if (!this.store.isCurrentDocTitleIntent(docId, generation)) return;
    if (editorKind === "text_document") {
      const server = this.framework.get(WorkspaceServerService).server;
      if (!server || !this.store.isServerBackedWorkspace()) {
        this.store.failDocTitleIntent(docId, generation);
        throw new Error("MIX_TEXT_DOC_UNAVAILABLE");
      }
      const workspaceId = this.framework.get(WorkspaceService).workspace.id;
      try {
        const renamed = await renameTextDocApi(
          server,
          { workspaceId, docId, title: newTitle },
          AbortSignal.timeout(30_000),
        );
        this.store.settleDocTitleIntent(docId, generation, renamed.title);
      } catch (error) {
        this.store.failDocTitleIntent(docId, generation);
        throw error;
      }
      return;
    }
    if (editorKind !== "standard") {
      this.store.failDocTitleIntent(docId, generation);
      throw new Error("Cannot rename document through Virgultum leaf store");
    }
    const ref = this.open(docId);
    if (!ref) throw new Error("Doc record not found");
    const { doc, release } = ref;
    const disposePriorityLoad = doc.addPriorityLoad(10);
    let priorityReleased = false;
    const releasePriority = () => {
      if (!priorityReleased) {
        priorityReleased = true;
        disposePriorityLoad();
      }
    };
    try {
      await doc.waitForSyncReady();
      if (!this.store.isCurrentDocTitleIntent(docId, generation)) return;
      doc.changeDocTitle(newTitle, generation);
      // Priority loading is needed to materialize and mutate the leaf doc, not
      // to wait for every sync peer to acknowledge it. Holding the priority
      // through that unbounded wait can starve the next newly created document.
      releasePriority();
      await this.store.waitForDocSynced(docId);
    } catch (error) {
      this.store.failDocTitleIntent(docId, generation);
      throw error;
    } finally {
      releasePriority();
      release();
    }
  }

  prepareTemplateVariables(options: TemplatePreparationOptions) {
    return prepareTemplateValues(options, {
      store: this.store,
      list: this.list,
      folders: () => this.framework.get(FolderStore),
    });
  }

  /** Native snapshot consumers share schema, storage and ID-remapping middleware. */
  createDocTransformer(remapIds = true) {
    const collection = this.store.getVirgultumCollection();
    return new Transformer({
      schema: getMyoxusWorkspaceSchema(),
      blobCRUD: collection.blobSync,
      docCRUD: {
        create: (id: string) => {
          this.createDoc({ id });
          const store = collection.getDoc(id)?.getStore({ id });
          if (!store) throw new Error("Failed to create linked document");
          return store;
        },
        get: (id: string) => collection.getDoc(id)?.getStore({ id }) ?? null,
        delete: (id: string) => collection.removeDoc(id),
      },
      middlewares: remapIds
        ? [replaceIdMiddleware(collection.idGenerator)]
        : [],
    });
  }

  private snapshotDocContent(
    docId: string,
    transformer: Transformer,
  ): DocSliceSnapshot {
    const doc = this.store.getVirgultumDoc(docId);
    if (!doc) throw new Error(`Document content not found: ${docId}`);
    const snapshot = transformer.sliceToSnapshot(
      Slice.fromModels(doc, [...(doc.root?.children ?? [])]),
    );
    if (!snapshot) throw new Error(`Failed to snapshot document: ${docId}`);
    return snapshot;
  }

  private async replaceDocContent(
    docId: string,
    snapshot: DocSliceSnapshot,
    transformer: Transformer,
    operation?: { write: (write: () => void) => void; rollback?: true },
  ) {
    const doc = this.store.getVirgultumDoc(docId);
    if (!doc) throw new Error(`Document content not found: ${docId}`);
    const remove = () => {
      if (operation?.rollback) {
        // The existing captured-operation fence owns this compensation. Its
        // newly inserted fixed owners must be removable without an editor unlock.
        const blocks = doc.spaceDoc.getMap<YMap<unknown>>("blocks");
        const children = doc.root?.yBlock.get("sys:children");
        if (!(children instanceof YArray))
          throw new TemplateInstantiationError("rollback-failed");
        const pending = children
          .toArray()
          .filter((id): id is string => typeof id === "string");
        const removed = new Set<string>();
        while (pending.length) {
          const id = pending.pop()!;
          if (removed.has(id)) continue;
          removed.add(id);
          const nested = blocks.get(id)?.get("sys:children");
          if (nested instanceof YArray)
            pending.push(
              ...nested
                .toArray()
                .filter((id): id is string => typeof id === "string"),
            );
        }
        doc.transact(() => {
          children.delete(0, children.length);
          removed.forEach((id) => blocks.delete(id));
        });
        return;
      }
      const children = [...(doc.root?.children ?? [])];
      if (children.some((child) => doc.hasFixedText(child)))
        throw new TemplateInstantiationError("application-failed");
      children.forEach((child) => doc.deleteBlock(child));
    };
    if (operation) operation.write(remove);
    else remove();
    const result = await transformer.snapshotToSlice(
      structuredClone(snapshot),
      doc,
      doc.root?.id,
      undefined,
      operation,
    );
    if (!result) throw new TemplateInstantiationError("application-failed");
  }

  async duplicate(sourceDocId: string, _targetDocId?: string) {
    const sourceRecord = this.list.doc$(sourceDocId).value;
    if (!sourceRecord || sourceRecord.trash$.value)
      throw new Error("Source doc record not found");
    const editorKind = await this.resolveAuthoritativeEditorKind(
      sourceDocId,
      AbortSignal.timeout(30_000),
    );
    if (editorKind === "text_document") {
      if (_targetDocId !== undefined) {
        throw new Error(
          "Text documents cannot duplicate into a pre-allocated target ID",
        );
      }
      return await this.duplicateTextDoc(sourceDocId, {
        title: getDuplicatedDocTitle(sourceRecord.title$.value),
      });
    }
    if (editorKind !== "standard") {
      throw new Error(
        "Unsupported document editor kind for Virgultum duplication",
      );
    }
    const sourceRef = this.open(sourceDocId);
    if (!sourceRef) throw new Error("Source doc record not found");
    const { release: sourceRelease, doc: sourceDoc } = sourceRef;
    let targetRef: ReturnType<DocsService["open"]> = null;
    let createdTarget: DocRecord | undefined;
    try {
      createdTarget = _targetDocId === undefined ? this.createDoc() : undefined;
      const targetDocId = _targetDocId ?? createdTarget!.id;
      targetRef = this.open(targetDocId);
      if (!targetRef) throw new Error("Target doc record not found");
      const { doc: targetDoc } = targetRef;
      await Promise.all([
        sourceDoc.waitForSyncReady(),
        targetDoc.waitForSyncReady(),
      ]);

      // Snapshot conversion owns exact source maps, unresolved heads and native
      // assets. A target ID is not success if content conversion failed.
      using transformer = this.createDocTransformer();
      const snapshot = this.snapshotDocContent(sourceDocId, transformer);
      // Only the detached destination copy receives new occurrence identities;
      // the source and its stored input answers remain untouched.
      remapDocumentFieldIdentities(snapshot, nanoid);
      await this.replaceDocContent(targetDocId, snapshot, transformer);

      // Remote duplication retains SQL identities and archived references through
      // the explicit copy path; it never stages a Yjs assignment for bootstrap.
      const labels = sourceDoc.workspace.scope.get(TagStore);
      const ids = await labels.getPageTags(sourceDocId);
      if (sourceDoc.workspace.flavour !== "local") {
        await waitForDocumentVersionSync(sourceDoc.workspace, targetDocId);
      }
      await labels.setPageTags(targetDocId, ids, sourceDocId);

      targetDoc.changeDocTitle(getDuplicatedDocTitle(sourceDoc.title$.value));

      const properties = sourceDoc.getProperties();
      const removedProperties = [
        "id",
        "isTemplate",
        "journal",
        "primaryMode",
        "pageWidth",
        "edgelessColorTheme",
        "integrationType",
      ];
      removedProperties.forEach((key) => {
        delete properties[key];
      });
      targetDoc.updateProperties(properties);
      return targetDocId;
    } catch (error) {
      // Never trash an explicitly supplied target. A newly allocated failed copy
      // remains recoverable in trash instead of opening as a false success.
      createdTarget?.moveToTrash();
      throw error;
    } finally {
      targetRef?.release();
      sourceRelease();
    }
  }

  /** Journal keeps its target title. Inspect only the body/table inputs, without
   * resolving unrelated account facts or waiting for a write acknowledgement. */
  async readJournalTemplateInputs(sourceDocId: string, signal: AbortSignal) {
    const record = this.list.doc$(sourceDocId).value;
    if (!record || record.trash$.value)
      throw new TemplateInstantiationError("source-unavailable");
    const ref = this.open(sourceDocId);
    if (!ref) throw new TemplateInstantiationError("source-unavailable");
    try {
      await ref.doc.waitForSyncReady(signal);
      signal.throwIfAborted();
      return templateInputNames(
        inspectTemplateSnapshot(
          this.snapshotDocContent(sourceDocId, this.createDocTransformer()),
          "",
        ).required,
      );
    } finally {
      ref.release();
    }
  }

  /** A synchronized, read-only inspection. Its positions expire on any native
   * source transaction; the caller owns release for the displayed result.
   */
  async checkTemplate(sourceDocId: string, signal: AbortSignal) {
    const record = this.list.doc$(sourceDocId).value;
    if (!record || record.trash$.value)
      throw new TemplateInstantiationError("source-unavailable");
    const ref = this.open(sourceDocId);
    if (!ref) throw new TemplateInstantiationError("source-unavailable");
    const stale$ = new LiveData(false);
    const onChange = (transaction: Transaction) => {
      if (transaction.changed.size) stale$.setValue(true);
    };
    let observing = false;
    let released = false;
    const release = () => {
      if (released) return;
      released = true;
      if (observing) ref.doc.yDoc.off("afterTransaction", onChange);
      observing = false;
      ref.release();
    };
    try {
      await ref.doc.waitForSyncReady(signal);
      await this.store.waitForTemplateSourceSynced(sourceDocId, signal);
      signal.throwIfAborted();
      const native = ref.doc.virgultumDoc;
      const snapshot = this.snapshotDocContent(
        sourceDocId,
        this.createDocTransformer(),
      );
      prepareTemplateTextProtection(snapshot);
      const title =
        (
          native.root?.props as { title?: Text } | undefined
        )?.title?.toString() ?? ref.doc.title$.value;
      const inspection = inspectTemplateSnapshot(
        snapshot,
        title,
        true,
        native.root?.id,
      );
      const revision = encodeStateAsUpdate(ref.doc.yDoc);
      ref.doc.yDoc.on("afterTransaction", onChange);
      observing = true;
      const diagnostics: TemplateCheckDiagnostic[] = inspection.diagnostics.map(
        (d) => ({ ...d, status: "error" }),
      );
      const capabilities = new Set(
        templateVariableCapabilities.map((entry) => entry.name),
      );
      const workspace = this.store.templateWorkspaceContext;
      const reasons = new Map<string, TemplateCheckDiagnostic["reason"]>();
      const statuses = new Map<string, TemplateCheckDiagnostic["status"]>();
      const targetFacts = new Set([
        "creator.name",
        "creator.email",
        "document.created_at.date",
        "document.created_at.time",
        "document.created_at.datetime",
      ]);
      const localFacts = new Set([
        ...allOptionalTemplateVariableNames,
        "date",
        "date_long",
        "weekday",
        "week",
        "calendar.iso_week_year",
        "month",
        "quarter",
        "year",
        "iso",
      ]);
      // No deferred-creation preflight: that boundary deliberately requires
      // target writes. RequestedValues with no target is the existing read path.
      await Promise.all(
        [...inspection.required].map(async (name) => {
          if (name.startsWith("input.")) {
            statuses.set(name, "input");
            return;
          }
          if (name !== MEMBER_REPEAT_SOURCE && !capabilities.has(name)) {
            reasons.set(name, "unknown-token");
            return;
          }
          if (targetFacts.has(name)) {
            statuses.set(name, "application");
            return;
          }
          if (name === "parent_page_title") {
            statuses.set(name, "context");
            reasons.set(name, "parent-unavailable");
            return;
          }
          if (name === "folder_name" || name === "folder.path") {
            statuses.set(name, "context");
            reasons.set(name, "folder-absent");
            return;
          }
          if (localFacts.has(name)) {
            statuses.set(name, "available");
            return;
          }
          if (name === "workspace.name" && workspace.name?.trim()) {
            statuses.set(name, "available");
            return;
          }
          try {
            const values = await this.store.readTemplateValues(
              [name],
              undefined,
              {},
              signal,
            );
            signal.throwIfAborted();
            if (name === MEMBER_REPEAT_SOURCE)
              validateTemplateRepeats(
                inspection.repeats.filter(
                  (repeat) => repeat.spec.source === MEMBER_REPEAT_SOURCE,
                ),
                values,
              );
            else if (typeof values[name] !== "string" || !values[name].trim())
              throw new TemplateInstantiationError("empty-field");
            statuses.set(name, "available");
          } catch (error) {
            signal.throwIfAborted();
            reasons.set(
              name,
              error instanceof TemplateInstantiationError
                ? error.reason
                : "metadata-unavailable",
            );
          }
        }),
      );
      for (const unit of inspection.units) {
        let ranges: ReturnType<typeof templateVariableRanges>;
        try {
          // Inspection already collected syntax failures; retain valid
          // neighboring tokens from this same native unit.
          ranges = templateVariableRanges(unit.text, () => {});
        } catch {
          continue;
        }
        for (const range of ranges) {
          if (
            inspection.diagnostics.some(
              (issue) =>
                issue.blockId === unit.blockId &&
                issue.kind === unit.kind &&
                issue.rowId === unit.rowId &&
                issue.columnId === unit.columnId &&
                issue.start === range.start &&
                issue.length === range.length,
            )
          )
            continue;
          const name = range.name;
          if (
            unit.repeatSpec &&
            name.startsWith(`${unit.repeatSpec.alias}.`) &&
            unit.scoped
          ) {
            const reason =
              reasons.get(unit.repeatSpec.source) ??
              (inspection.diagnostics.some(
                (d) =>
                  d.reason === "repeat-invalid" &&
                  d.blockId === unit.blockId &&
                  d.rowId === unit.rowId,
              )
                ? "repeat-invalid"
                : undefined);
            diagnostics.push({
              ...unit,
              ...range,
              name,
              status: reason ? "error" : "available",
              reason,
            });
          } else {
            const reason = reasons.get(name);
            diagnostics.push({
              ...unit,
              ...range,
              name,
              status: statuses.get(name) ?? "error",
              reason,
            });
          }
        }
      }
      return {
        sourceDocId,
        revision,
        diagnostics,
        nativeFields: inspection.nativeFields,
        stale$,
        release,
        isCurrent: () => {
          if (stale$.value) return false;
          const current = encodeStateAsUpdate(ref.doc.yDoc);
          return (
            current.length === revision.length &&
            current.every((byte, index) => byte === revision[index])
          );
        },
      };
    } catch (error) {
      release();
      throw error;
    }
  }

  /**
   * Low-level document operation used only by TemplateInstantiationService.
   * Product surfaces must not bypass the template service because title and
   * regional-variable policy live there.
   */
  async applyTemplate({
    sourceDocId,
    targetDocId: requestedTargetDocId,
    title: titleInput,
    variables,
    inputValues = {},
    requestInputs,
    regionalPreferences,
    applicationDate,
    creationContext,
    signal: operationSignal,
  }: ApplyTemplateOptions): Promise<string> {
    const sourceRecord = this.list.doc$(sourceDocId).value;
    if (!sourceRecord || sourceRecord.trash$.value) {
      throw new TemplateInstantiationError("source-unavailable");
    }
    if (sourceDocId === requestedTargetDocId) {
      throw new TemplateInstantiationError("source-is-target");
    }
    const precheckDeadline = operationSignal
      ? undefined
      : new AbortController();
    const precheckTimer = precheckDeadline
      ? setTimeout(
          () =>
            precheckDeadline.abort(
              new TemplateInstantiationError("sync-timeout"),
            ),
          30_000,
        )
      : undefined;
    const precheckSignal = AbortSignal.any([
      this.templateAbort.signal,
      ...(operationSignal ? [operationSignal] : []),
      ...(precheckDeadline ? [precheckDeadline.signal] : []),
    ]);
    try {
      const sourceEditorKind = await waitForTemplateOperation(
        this.resolveAuthoritativeEditorKind(sourceDocId, precheckSignal),
        precheckSignal,
      );
      if (sourceEditorKind !== "standard") {
        throw new TemplateInstantiationError("source-unavailable");
      }
      if (requestedTargetDocId) {
        const targetEditorKind = await waitForTemplateOperation(
          this.resolveAuthoritativeEditorKind(
            requestedTargetDocId,
            precheckSignal,
          ),
          precheckSignal,
        );
        if (targetEditorKind !== "standard") {
          throw new TemplateInstantiationError("source-unavailable");
        }
      }
    } finally {
      clearTimeout(precheckTimer);
    }

    const createdTarget = requestedTargetDocId === undefined;
    let targetDocId = requestedTargetDocId;
    const sourceRef = this.open(sourceDocId);
    let targetRef = targetDocId ? this.open(targetDocId) : null;
    if (!sourceRef || (!createdTarget && !targetRef)) {
      sourceRef?.release();
      targetRef?.release();
      throw new TemplateInstantiationError("source-unavailable");
    }

    const { release: sourceRelease, doc: sourceDoc } = sourceRef;
    let targetSnapshot: DocSliceSnapshot | undefined;
    let transformer: Transformer | undefined;
    let rollbackTransformer: Transformer | undefined;
    let changed = false;
    let ownWrite = false;
    let conflict = false;
    let forwardFinished = false;
    let targetTitle: string | undefined;
    let targetProperties: ReturnType<Doc["getProperties"]> | undefined;
    let copiedPropertyKeys: string[] = [];
    const conflictController = new AbortController();
    // Product callers pass the deadline that began before source validation.
    // The fallback keeps this low-level boundary finite for internal tooling.
    const fallbackController = operationSignal
      ? undefined
      : new AbortController();
    const fallbackTimer = fallbackController
      ? setTimeout(
          () =>
            fallbackController.abort(
              new TemplateInstantiationError("sync-timeout"),
            ),
          30_000,
        )
      : undefined;
    const deadlineSignal = operationSignal ?? fallbackController!.signal;
    const signal = AbortSignal.any([
      deadlineSignal,
      conflictController.signal,
      this.templateAbort.signal,
    ]);
    const onChange = (transaction: Transaction) => {
      if (!ownWrite && transaction.changed.size > 0) {
        conflict = true;
        conflictController.abort(new TemplateInstantiationError("conflict"));
      }
    };
    let observing = false;
    const observations: Subscription[] = [];
    const assertUnchanged = () => {
      if (conflict) throw new TemplateInstantiationError("conflict");
    };
    const write = (callback: () => void) => {
      signal.throwIfAborted();
      if (forwardFinished) throw new TemplateInstantiationError("cancelled");
      assertUnchanged();
      ownWrite = true;
      changed = true;
      try {
        callback();
      } finally {
        ownWrite = false;
      }
    };

    try {
      // Resolve at operation time: the template catalogue itself owns a
      // DocsService-backed list. This also guards callers below the instantiator.
      const metadata = await waitForTemplateOperation(
        this.framework
          .get(TemplateDocService)
          .assertDocumentTemplateSource(sourceDocId, signal),
        signal,
      );
      await Promise.all([
        sourceDoc.waitForSyncReady(signal),
        targetRef?.doc.waitForSyncReady(signal),
      ]);
      transformer = this.createDocTransformer();
      const source = captureTemplateSource(
        sourceRef,
        transformer,
        typeof titleInput === "function"
          ? (title) => titleInput(title, metadata?.titlePolicy ?? "template")
          : titleInput,
      );
      const {
        title,
        inspection: { required: requested, repeats },
        inputNames: names,
      } = source;
      const properties = { ...source.properties };
      for (const key of [
        "id",
        "createdBy",
        "updatedBy",
        "isTemplate",
        "journal",
        "primaryMode",
        "pageWidth",
        "edgelessColorTheme",
        "integrationType",
      ]) {
        delete properties[key];
      }
      copiedPropertyKeys = Object.keys(properties);
      let inputs = normalizeTemplateInputs([], {});
      if (names.length) {
        try {
          inputs = normalizeTemplateInputs(names, inputValues);
        } catch (error) {
          if (!requestInputs) throw error;
          inputs = normalizeTemplateInputs(
            names,
            await requestInputs(names, signal),
          );
        }
      }
      signal.throwIfAborted();
      const resolved = await this.prepareTemplateVariables({
        sourceDocId,
        targetDocId,
        requested,
        repeats,
        variables,
        inputs,
        creationContext,
        applicationDate,
        regionalPreferences,
        signal,
      });

      // Source capture and all target-independent validation precede creation.
      // Only committed creator/time facts remain pending inside compensation.
      signal.throwIfAborted();
      if (createdTarget) {
        targetDocId = this.createDoc().id;
        targetRef = this.open(targetDocId);
        if (!targetRef)
          throw new TemplateInstantiationError("source-unavailable");
        await waitForTemplateOperation(
          this.store.waitForCreateAcknowledgement(targetDocId, signal),
          signal,
        );
        await targetRef.doc.waitForSyncReady(signal);
      }
      if (!targetRef || !targetDocId)
        throw new TemplateInstantiationError("source-unavailable");
      const targetDoc = targetRef.doc;
      targetSnapshot = this.snapshotDocContent(targetDocId, transformer);
      const targetNative = targetDoc.virgultumDoc;
      if (
        targetNative.root?.children.some((child) =>
          targetNative.hasFixedText(child),
        )
      )
        throw new TemplateInstantiationError("application-failed");
      targetTitle = targetDoc.title$.value;
      targetProperties = { ...targetDoc.getProperties() };
      let expectedTitle = targetTitle;
      let expectedProperties = targetProperties;
      const markConflict = () => {
        conflict = true;
        conflictController.abort(new TemplateInstantiationError("conflict"));
      };
      observations.push(
        targetDoc.meta$.subscribe((meta) => {
          if (!observing) return;
          if (ownWrite) expectedTitle = meta.title ?? "";
          else if ((meta.title ?? "") !== expectedTitle || meta.trash)
            markConflict();
        }),
      );
      observations.push(
        targetDoc.properties$.subscribe((value) => {
          if (!observing) return;
          if (ownWrite) expectedProperties = { ...value };
          else if (!isEqual(value, expectedProperties)) markConflict();
        }),
      );
      if (this.store.templateWorkspaceContext.serverBacked)
        observations.push(
          this.store.watchTemplateSyncFailure(targetDocId, () =>
            conflictController.abort(
              new TemplateInstantiationError("cancelled"),
            ),
          ),
        );
      targetDoc.yDoc.on("afterTransaction", onChange);
      observing = true;
      Object.assign(
        resolved,
        await this.resolveAutomaticTemplateVariables(
          requested,
          targetDocId,
          regionalPreferences,
          signal,
        ),
      );
      signal.throwIfAborted();
      assertUnchanged();

      // Resolve repeats and substitutions off-document. Sealing must precede
      // the first target write, without preventing prototype removal in staging.
      const stage = createReadonlySnapshotWorkspace(
        this.store.getVirgultumCollection().id,
      );
      let templateBody: DocSliceSnapshot;
      let unresolved: string[];
      try {
        const detached = stage.loadSnapshot(sourceDocId, source.revision, {
          readonly: false,
        });
        unresolved = applyNativeTemplateValues(detached, resolved);
        using stagingTransformer = detached.getTransformer();
        const prepared = stagingTransformer.sliceToSnapshot(
          Slice.fromModels(detached, [...(detached.root?.children ?? [])]),
        );
        if (!prepared)
          throw new TemplateInstantiationError("application-failed");
        templateBody = prepared;
        removeUnboundTemplateReferences(templateBody);
        initializeTemplateDocumentFields(templateBody);
        prepareTemplateTextProtection(templateBody, true);
      } finally {
        stage.dispose();
      }
      const resolvedTitle =
        title === undefined
          ? undefined
          : replaceTemplateVariables(title, scalarTemplateVariables(resolved));
      const unresolvedUnique = [...new Set(unresolved)].sort();
      if (unresolvedUnique.length > 0) {
        throw new TemplateInstantiationError("unresolved-variable");
      }
      await waitForTemplateOperation(
        this.replaceDocContent(targetDocId, templateBody, transformer, {
          write,
        }),
        signal,
      );
      let propertyWrite: unknown;
      expectedProperties = { ...targetProperties, ...properties };
      write(() => {
        propertyWrite = targetDoc.updateProperties(properties);
      });
      await waitForTemplateOperation(Promise.resolve(propertyWrite), signal);
      signal.throwIfAborted();
      if (resolvedTitle !== undefined) {
        expectedTitle = resolvedTitle;
        write(() => targetDoc.changeDocTitle(resolvedTitle));
      }
      await waitForTemplateOperation(
        this.store.waitForDocSynced(targetDocId, signal),
        signal,
      );
      return targetDocId;
    } catch (error) {
      forwardFinished = true;
      const failure = conflict
        ? new TemplateInstantiationError("conflict", { cause: error })
        : error instanceof TemplateInstantiationError
          ? error
          : signal.aborted
            ? new TemplateInstantiationError("cancelled", {
                cause: signal.reason,
              })
            : new TemplateInstantiationError("application-failed", {
                cause: error,
              });
      logger.error("Template instantiation failed", { reason: failure.reason });
      // A collaborator's work takes precedence over compensation, including on
      // a newly created target. Never trash or restore a concurrently edited doc.
      if (conflict) throw failure;
      const rollbackSignal = AbortSignal.timeout(30_000);
      const rollbackWrite = (callback: () => void) => {
        rollbackSignal.throwIfAborted();
        assertUnchanged();
        ownWrite = true;
        try {
          callback();
        } finally {
          ownWrite = false;
        }
      };
      try {
        const targetDoc = targetRef?.doc;
        if (createdTarget && targetDocId) {
          const createdId = targetDocId;
          rollbackWrite(() => this.moveManyToTrash([createdId]));
        } else if (
          targetDoc &&
          targetDocId &&
          changed &&
          transformer &&
          targetSnapshot
        ) {
          // Restoring is not duplication: retain IDs used by block links and
          // surface relations in the original target snapshot.
          rollbackTransformer = this.createDocTransformer(false);
          await waitForTemplateOperation(
            this.replaceDocContent(
              targetDocId,
              targetSnapshot,
              rollbackTransformer,
              {
                write: rollbackWrite,
                rollback: true,
              },
            ),
            rollbackSignal,
          );
          let restore: unknown;
          rollbackWrite(() => {
            restore = targetDoc.updateProperties({
              ...Object.fromEntries(
                copiedPropertyKeys.map((key) => [key, null]),
              ),
              ...targetProperties,
            });
            if (targetTitle !== undefined)
              targetDoc.changeDocTitle(targetTitle);
          });
          await waitForTemplateOperation(
            Promise.resolve(restore),
            rollbackSignal,
          );
          await waitForTemplateOperation(
            this.store.waitForDocSynced(targetDocId, rollbackSignal),
            rollbackSignal,
          );
        }
      } catch (rollbackError) {
        const rollbackFailure = new TemplateInstantiationError(
          conflict ? "conflict" : "rollback-failed",
          { cause: rollbackError, targetDocId },
        );
        logger.error("Template target rollback failed", {
          reason: rollbackFailure.reason,
        });
        throw rollbackFailure;
      }
      throw failure;
    } finally {
      forwardFinished = true;
      if (fallbackTimer !== undefined) clearTimeout(fallbackTimer);
      if (observing) targetRef?.doc.yDoc.off("afterTransaction", onChange);
      observations.forEach((subscription) => subscription.unsubscribe());
      transformer?.[Symbol.dispose]();
      rollbackTransformer?.[Symbol.dispose]();
      sourceRelease();
      targetRef?.release();
    }
  }

  private async resolveAutomaticTemplateVariables(
    requested: ReadonlySet<string>,
    targetId: string,
    preferences: RegionalFormatPreferences,
    signal: AbortSignal,
  ): Promise<Record<string, string>> {
    const needsCreator =
      requested.has("creator.name") || requested.has("creator.email");
    const needsTime = [...requested].some((path) =>
      path.startsWith("document.created_at."),
    );
    if (!needsCreator && !needsTime) return {};
    const values = await this.store.readTemplateValues(
      [...requested].filter(
        (path) =>
          path === "creator.name" ||
          path === "creator.email" ||
          path.startsWith("document.created_at."),
      ),
      targetId,
      {},
      signal,
    );
    return formatTemplateCreationValues(requested, values, preferences);
  }

  setDocJournalDate(docId: string, date: string | null) {
    return this.list.doc$(docId).value?.setJournalDate(date);
  }
}
