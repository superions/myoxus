// SPDX-License-Identifier: AGPL-3.0-or-later
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import { LiveData } from "@myoxus/infra";
import type { FetchService } from "../server/services/fetch";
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
};

type ImportContext = {
  workspaceId: () => string;
  transport: () => FetchService | undefined;
  canCreate: () => Promise<boolean>;
  read: (id: string, signal: AbortSignal) => Promise<Summary>;
};

function failure(status: number): Failure {
  if (status === 401 || status === 403 || status === 404) return "permission";
  if (status === 413) return "size";
  if (status === 507) return "quota";
  if ([400, 415, 422].includes(status)) return "format";
  return status >= 500 || status === 408 ? "uncertain" : "failed";
}

/** Workspace-owned, single-flight operation. Keep the source and UUID together
 * across an ambiguous response. Once acknowledged, retry only the authorized read. */
export class WorkbookImport {
  readonly state$ = new LiveData<WorkbookImportAttempt | null>(null);
  private controller?: AbortController;
  private source?: Source;
  private receipt?: { id: string; title: string };
  private sent = false;
  private disposed = false;

  constructor(private readonly context: ImportContext) {}

  begin(pick: () => Promise<Source | undefined>) {
    const current = this.state$.value;
    if (this.disposed) return;
    if (
      current &&
      (this.controller ||
        (current.status === "error" && current.reason === "uncertain"))
    )
      return current.operationId;
    this.clear();
    const id = createOperationUuid();
    void this.run(id, pick);
    return id;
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
        if (
          !file ||
          !/\.xlsx$/i.test(file.name) ||
          ("blobKey" in file ? !file.blobKey : !file.size)
        )
          return fail("format");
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
          });
        } else {
          body = new FormData();
          body.set("file", file);
          body.set("operationId", operationId);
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
        if (!response.ok) return fail(failure(response.status));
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
