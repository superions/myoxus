// SPDX-License-Identifier: AGPL-3.0-or-later
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import { LiveData } from "@myoxus/infra";
import type { FetchService } from "../server/services/fetch";
import { isWorkbookFile } from "./preview";
import type { WorkbookReader } from "./reader";

type Summary = Awaited<ReturnType<WorkbookReader["info"]>>;
export type WorkbookAttachment = { blobKey: string; name: string };
type Source = File | WorkbookAttachment;
type Failure =
  | "format"
  | "permission"
  | "size"
  | "quota"
  | "unavailable"
  | "uncertain"
  | "failed";
type Result =
  | { status: "selecting" | "uploading" | "reading" }
  | { status: "error"; reason: Failure }
  | { status: "complete"; id: string; title: string; info?: Summary };

export type WorkbookImportAttempt = Result & {
  operationId: string;
  filename?: string;
  folderId?: string;
};

type ImportContext = {
  workspaceId: () => string;
  transport: () => FetchService | undefined;
  canCreate: () => Promise<boolean>;
  read: (id: string, signal: AbortSignal) => Promise<Summary>;
};

function normalizeWorkbookFilename(name?: string | null): string {
  const trimmed = (name ?? "").trim();
  if (/.+\.xlsx$/i.test(trimmed)) return trimmed;
  const base = trimmed.replace(/\.+$/, "") || "workbook";
  return `${base}.xlsx`;
}

function classifyWorkbookImportFailure(
  status: number,
  code?: unknown,
): Failure {
  if (status === 401 || status === 403 || status === 404) return "permission";
  if (status === 413) return "size";
  if (status === 507) return "quota";
  if (code === "invalid_folder") return "unavailable";
  if ([400, 415, 422].includes(status)) return "format";
  return status >= 500 || status === 408 ? "uncertain" : "failed";
}

/** Workspace-owned, single-flight operation. Keep the source and UUID together
 * across an ambiguous response. Once acknowledged, retry only the authorized read. */
export class WorkbookImport {
  readonly state$ = new LiveData<WorkbookImportAttempt | null>(null);
  private controller?: AbortController;
  private source?: Source;
  private folderId?: string;
  private receipt?: { id: string; title: string };
  private sent = false;
  private disposed = false;

  constructor(private readonly context: ImportContext) {}

  isBusy(): boolean {
    return Boolean(this.controller);
  }

  start(
    pick: () => Promise<Source | undefined>,
    options?: { folderId?: string },
  ) {
    const current = this.state$.value;
    if (this.disposed) return;
    if (
      current &&
      (this.controller ||
        (current.status === "error" && current.reason === "uncertain"))
    )
      return current.operationId;
    this.clear();
    this.folderId = options?.folderId;
    const id = createOperationUuid();
    void this.run(id, pick);
    return id;
  }

  /** Run one workbook import attempt to completion and return its terminal state.
   * Returns `null` if another import or uncertain receipt currently owns this service. */
  async import(
    pick: () => Promise<Source | undefined>,
    options?: { folderId?: string },
  ): Promise<WorkbookImportAttempt | null> {
    const current = this.state$.value;
    if (this.disposed) return null;
    if (
      current &&
      (this.controller ||
        (current.status === "error" && current.reason === "uncertain"))
    ) {
      return null;
    }
    this.clear();
    this.folderId = options?.folderId;
    const id = createOperationUuid();
    await this.run(id, pick);
    const finalState = this.state$.value;
    return finalState?.operationId === id ? finalState : null;
  }

  /** Reset a terminal completed or non-uncertain error attempt after batch consumption. */
  dismissTerminal(id: string) {
    const current = this.state$.value;
    if (!current || current.operationId !== id || this.controller) return;
    if (
      current.status === "complete" ||
      (current.status === "error" && current.reason !== "uncertain")
    ) {
      this.clear();
    }
  }

  retry(id: string) {
    if (
      this.state$.value?.operationId === id &&
      !this.controller &&
      !this.disposed &&
      (this.source || this.receipt)
    )
      void this.run(id);
  }

  cancel(id: string) {
    if (this.state$.value?.operationId !== id) return;
    if (this.controller && this.sent && !this.receipt) {
      this.controller.abort();
      this.controller = undefined;
      this.state$.next({
        operationId: id,
        filename: this.source?.name,
        ...(this.folderId ? { folderId: this.folderId } : {}),
        status: "error",
        reason: "uncertain",
      });
    } else this.clear();
  }

  dispose() {
    this.disposed = true;
    this.clear();
  }

  private clear() {
    this.controller?.abort();
    this.controller = undefined;
    this.sent = false;
    this.source = undefined;
    this.folderId = undefined;
    this.receipt = undefined;
    this.state$.next(null);
  }

  private async run(
    operationId: string,
    pick?: () => Promise<Source | undefined>,
  ) {
    const controller = new AbortController();
    const { signal } = controller;
    this.controller = controller;
    const publish = (result: Result) => {
      if (!signal.aborted)
        this.state$.next({
          operationId,
          filename: this.source?.name,
          ...(this.folderId ? { folderId: this.folderId } : {}),
          ...result,
        });
    };
    const fail = (reason: Failure) => publish({ status: "error", reason });
    try {
      if (pick) {
        publish({ status: "selecting" });
        const file = await pick();
        if (signal.aborted) return;
        if (!file) return this.clear();
        this.source = file;
      }
      if (!this.receipt) {
        const file = this.source;
        const validSource =
          Boolean(file) &&
          (file && "blobKey" in file
            ? /.+\.xlsx$/i.test(file.name) && Boolean(file.blobKey)
            : Boolean(file && isWorkbookFile(file) && file.size > 0));
        if (!file || !validSource) return fail("format");
        if ("size" in file && file.size > 32 * 1024 * 1024) return fail("size");
        publish({ status: "uploading" });
        const server = this.context.transport();
        if (!server || !navigator.onLine) return fail("unavailable");
        const allowed = await this.context.canCreate();
        if (signal.aborted) return;
        if (!allowed) return fail("permission");
        let path = `/api/workspaces/${encodeURIComponent(this.context.workspaceId())}/docs/import/xlsx`;
        let body: FormData | string;
        if ("blobKey" in file) {
          // A retry sends the same blob key and receipt. Never read or upload
          // an attachment through the browser to turn it into a workbook.
          path += "/from-blob";
          body = JSON.stringify({
            blobKey: file.blobKey,
            filename: file.name,
            operationId,
            ...(this.folderId ? { folderId: this.folderId } : {}),
          });
        } else {
          body = new FormData();
          body.set("file", file, normalizeWorkbookFilename(file.name));
          body.set("operationId", operationId);
          if (this.folderId) {
            body.set("folderId", this.folderId);
          }
        }
        this.sent = true;
        const response = await server.fetch(path, {
          method: "POST",
          headers:
            typeof body === "string"
              ? { "content-type": "application/json" }
              : undefined,
          body,
          credentials: "include",
          signal,
          timeout: 130_000,
          throwOnHttpError: false,
        });
        if (signal.aborted) return;
        if (!response.ok) {
          const payload = (await response.json().catch(() => ({}))) as {
            code?: unknown;
          };
          return fail(
            classifyWorkbookImportFailure(response.status, payload?.code),
          );
        }
        const result = await response.json();
        if (signal.aborted) return;
        if (
          ![200, 201].includes(response.status) ||
          typeof result?.id !== "string" ||
          !result.id ||
          typeof result.title !== "string"
        )
          return fail("uncertain");
        this.receipt = { id: result.id, title: result.title };
        this.source = undefined;
      }
      publish({ status: "reading" });
      const receipt = this.receipt;
      const info = await this.context
        .read(
          receipt.id,
          AbortSignal.any([signal, AbortSignal.timeout(30_000)]),
        )
        .catch(() => undefined);
      publish({ status: "complete", ...receipt, info });
    } catch (error) {
      if (signal.aborted) return;
      if (!this.sent && error instanceof Error && error.name === "AbortError")
        this.clear();
      else fail(this.sent ? "uncertain" : "failed");
    } finally {
      if (this.controller === controller) this.controller = undefined;
    }
  }
}
