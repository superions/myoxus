// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { showAILoginRequired$ } from "@myoxus/core/components/myoxus/auth/ai-login-required";
import type { AIToolsConfig } from "@myoxus/core/modules/ai-button";
import { downloadBlob } from "@myoxus/core/utils/resource";
import { UserFriendlyError } from "@myoxus/error";
import {
  addContextBlobMutation,
  addContextCategoryMutation,
  addContextDocMutation,
  addContextFileMutation,
  applyDocUpdatesMutation,
  cleanupCopilotSessionMutation,
  CopilotExportFormat,
  createCopilotContextMutation,
  createCopilotMessageMutation,
  createCopilotSessionMutation,
  createCopilotSessionWithHistoryMutation,
  exportCopilotMessageMutation,
  forkCopilotSessionMutation,
  getCopilotHistoriesQuery,
  getCopilotHistoryIdsQuery,
  getCopilotRecentSessionsQuery,
  getCopilotSessionQuery,
  getCopilotSessionsQuery,
  getWorkspaceEmbeddingStatusQuery,
  type GraphQLQuery,
  listContextObjectQuery,
  listContextQuery,
  matchContextQuery,
  type PaginationInput,
  type QueryOptions,
  type QueryResponse,
  removeContextBlobMutation,
  removeContextCategoryMutation,
  removeContextDocMutation,
  removeContextFileMutation,
  type RequestOptions,
  retryContextFileMutation,
  updateCopilotSessionMutation,
} from "@myoxus/graphql";
import type { EditorHost } from "@virgultum/editor/std";

import {
  type CopilotGeneratedFile,
  StreamObjectSchema,
} from "../conversation/types";
import {
  type AttachmentPersister,
  type MessageAttachment,
  resolveCreateMessageAttachments,
} from "../provider/request-attachments";
import {
  type AIError,
  GeneralNetworkError,
  type PromptKey,
  RequestTimeoutError,
  UnauthorizedError,
} from "./types";

export enum StreamEndpoint {
  StreamObject = "stream-object",
  Workflow = "workflow",
}

/**
 * Extracts displayable text from a streamed SSE chunk.
 *
 * `StreamEndpoint.StreamObject` and `StreamEndpoint.Workflow` emit JSON frames
 * such as `{"type":"text-delta","textDelta":"..."}`, reasoning frames, and tool
 * frames. Plain text streams emit raw strings. Returning `""` for non-text JSON
 * frames prevents raw JSON from leaking into inline AI panels or workflows.
 */
export function extractStreamDeltaText(chunk: string): string {
  const trimmed = chunk.trim();
  if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
    try {
      const parsed = StreamObjectSchema.safeParse(JSON.parse(trimmed));
      if (parsed.success) {
        return parsed.data.type === "text-delta" ? parsed.data.textDelta : "";
      }
    } catch {
      // Not valid JSON; fall through as raw text.
    }
  }
  return chunk;
}

export type StreamFrame = { type: "message" | "attachment"; data: string };

type GqlRunner = <Q extends GraphQLQuery>(
  options: QueryOptions<Q>,
) => Promise<QueryResponse<Q>>;

type EventSourceBuilder = (url: string, init?: EventSourceInit) => EventSource;
type FetchLike = (url: string, init?: RequestInit) => Promise<Response>;
type Vars<Q extends GraphQLQuery> = RequestOptions<Q>["variables"];
type OptsArg<Q extends GraphQLQuery> =
  Vars<Q> extends { options: infer O } ? O : never;

function makeAbortError(reason?: unknown): Error {
  if (reason instanceof Error && reason.name === "AbortError") return reason;
  const err = new Error(
    typeof reason === "string" && reason ? reason : "Operation aborted",
  );
  err.name = "AbortError";
  return err;
}

export function mapCopilotError(raw: unknown): AIError {
  if (
    raw instanceof UnauthorizedError ||
    raw instanceof GeneralNetworkError ||
    raw instanceof RequestTimeoutError
  ) {
    return raw;
  }
  const u =
    raw instanceof UserFriendlyError ? raw : UserFriendlyError.fromAny(raw);
  if (u.status === 401) return new UnauthorizedError();
  return new GeneralNetworkError(
    u.code ? `${u.code}: ${u.message}\nIdentify: ${u.name}` : u.message,
    u.code,
  );
}

export function handleCopilotError(raw: unknown): AIError {
  const err = mapCopilotError(raw);
  if (err instanceof UnauthorizedError) {
    showAILoginRequired$.next(true);
  }
  return err;
}

export async function downloadSavedCopilotFile(
  fetchFile: FetchLike,
  file: CopilotGeneratedFile,
  stillMounted: () => boolean = () => true,
): Promise<void> {
  const res = await fetchFile(file.downloadUrl);
  if (!res.ok) throw new Error(`Copilot file download failed (${res.status})`);
  const blob = await res.blob();
  if (stillMounted()) await downloadBlob(blob, file.fileName);
}

function decodeStreamErrorFrame(raw: unknown): Error {
  if (typeof raw !== "string" || !raw) {
    return new GeneralNetworkError(
      "Copilot connection ended before completion",
    );
  }
  try {
    const body = JSON.parse(raw) as { code?: unknown; message?: unknown };
    if (typeof body.message === "string" && body.message) {
      const code = typeof body.code === "string" ? body.code : undefined;
      return new GeneralNetworkError(
        code ? `${code}: ${body.message}` : body.message,
        code,
      );
    }
  } catch {
    // Reject opaque payload without echoing private server internals.
  }
  return new GeneralNetworkError("Invalid Copilot stream error response");
}

function parseRetrievalStatusPayload(
  raw: string,
): VirgultumPresets.RetrievalStatusDetail | null {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (typeof parsed.available !== "boolean") return null;
    const semanticState =
      parsed.semanticState === "available" ||
      parsed.semanticState === "unconfigured" ||
      parsed.semanticState === "processing" ||
      parsed.semanticState === "unavailable"
        ? parsed.semanticState
        : undefined;
    return {
      available: parsed.available,
      ...(typeof parsed.nativeSearchAvailable === "boolean"
        ? { nativeSearchAvailable: parsed.nativeSearchAvailable }
        : {}),
      ...(typeof parsed.semanticAvailable === "boolean"
        ? { semanticAvailable: parsed.semanticAvailable }
        : {}),
      ...(semanticState ? { semanticState } : {}),
      ...(typeof parsed.toolsSupported === "boolean"
        ? { toolsSupported: parsed.toolsSupported }
        : {}),
      ...(Array.isArray(parsed.availableTools)
        ? {
            availableTools: parsed.availableTools.filter(
              (item): item is string => typeof item === "string",
            ),
          }
        : {}),
    };
  } catch {
    return null;
  }
}

/**
 * Pull-based async iterable adapter over EventSource with deterministic timer
 * and listener cleanup on completion, abort, or timeout.
 */
export function toTextStream(
  source: EventSource,
  options?: {
    timeout?: number | null;
    signal?: AbortSignal;
    onRetrievalStatus?: (available: boolean) => void;
    onRetrievalDetail?: (
      detail: VirgultumPresets.RetrievalStatusDetail,
    ) => void;
  },
): AsyncIterable<StreamFrame> {
  const timeoutMs = options?.timeout === undefined ? 60_000 : options.timeout;
  const signal = options?.signal;
  const onRetrieval = options?.onRetrievalStatus;
  const onRetrievalDetail = options?.onRetrievalDetail;

  return {
    [Symbol.asyncIterator](): AsyncIterator<StreamFrame> {
      const pending: StreamFrame[] = [];
      let failure: Error | null = null;
      let closed = false;
      let disposed = false;
      let notify: (() => void) | null = null;
      let timer: ReturnType<typeof setTimeout> | null = null;

      const pulse = () => {
        const cb = notify;
        notify = null;
        cb?.();
      };

      const stopTimer = () => {
        if (timer !== null) {
          clearTimeout(timer);
          timer = null;
        }
      };

      const armTimer = () => {
        stopTimer();
        if (disposed || closed || timeoutMs === null || timeoutMs <= 0) return;
        timer = setTimeout(
          () => terminate(new RequestTimeoutError()),
          timeoutMs,
        );
      };

      const onMsg = (e: Event) => {
        if (closed || disposed) return;
        const data = (e as MessageEvent).data;
        if (typeof data === "string") {
          pending.push({ type: "message", data });
          armTimer();
          pulse();
        }
      };

      const onAtt = (e: Event) => {
        if (closed || disposed) return;
        const data = (e as MessageEvent).data;
        if (typeof data === "string") {
          pending.push({ type: "attachment", data });
          armTimer();
          pulse();
        }
      };

      const onStatus = (e: Event) => {
        if (closed || disposed || (!onRetrieval && !onRetrievalDetail)) return;
        const raw = (e as MessageEvent).data;
        if (typeof raw !== "string") return;
        const detail = parseRetrievalStatusPayload(raw);
        if (!detail) return;
        onRetrieval?.(detail.available);
        onRetrievalDetail?.(detail);
      };

      const onDone = () => {
        if (closed || disposed) return;
        closed = true;
        cleanup();
        pulse();
      };

      const onErr = (e: Event) => {
        if (closed || disposed) return;
        terminate(decodeStreamErrorFrame((e as MessageEvent).data));
      };

      const onAbort = () => terminate(makeAbortError(signal?.reason));

      const cleanup = () => {
        if (disposed) return;
        disposed = true;
        stopTimer();
        signal?.removeEventListener("abort", onAbort);
        source.removeEventListener("message", onMsg);
        source.removeEventListener("attachment", onAtt);
        source.removeEventListener("done", onDone);
        source.removeEventListener("error", onErr);
        source.removeEventListener("retrieval-status", onStatus);
        try {
          source.close();
        } catch {
          // Safe to ignore already-closed source.
        }
      };

      const terminate = (err: Error) => {
        if (closed) return;
        failure = err;
        closed = true;
        cleanup();
        pulse();
      };

      source.addEventListener("message", onMsg);
      source.addEventListener("attachment", onAtt);
      source.addEventListener("done", onDone);
      source.addEventListener("error", onErr);
      source.addEventListener("retrieval-status", onStatus);

      if (signal?.aborted) {
        terminate(makeAbortError(signal.reason));
      } else {
        signal?.addEventListener("abort", onAbort, { once: true });
        armTimer();
      }

      return {
        async next(): Promise<IteratorResult<StreamFrame>> {
          while (true) {
            if (pending.length > 0) {
              return { done: false, value: pending.shift()! };
            }
            if (failure) {
              const err = failure;
              failure = null;
              throw err;
            }
            if (closed) return { done: true, value: undefined };
            await new Promise<void>((resolve) => {
              notify = resolve;
            });
          }
        },
        async return(): Promise<IteratorResult<StreamFrame>> {
          closed = true;
          cleanup();
          return { done: true, value: undefined };
        },
      };
    },
  };
}

/**
 * Parses a standard `text/event-stream` Response body via ReadableStream with
 * deterministic per-chunk idle timeout, abort wakeup, and reader cleanup.
 */
export async function* streamFetchSse(
  response: Response,
  options?: {
    timeout?: number | null;
    signal?: AbortSignal;
    onRetrievalStatus?: (available: boolean) => void;
    onRetrievalDetail?: (
      detail: VirgultumPresets.RetrievalStatusDetail,
    ) => void;
  },
): AsyncGenerator<StreamFrame> {
  if (!response.ok) {
    if (response.status === 401) throw new UnauthorizedError();
    throw new GeneralNetworkError(`Copilot stream HTTP ${response.status}`);
  }
  const reader = response.body?.getReader();
  if (!reader) return;
  const timeoutMs = options?.timeout === undefined ? 60_000 : options.timeout;
  const signal = options?.signal;
  const decoder = new TextDecoder();
  let carry = "";
  let kind = "message";
  let linesBuf: string[] = [];

  const readNextChunk = async (): Promise<
    ReadableStreamReadResult<Uint8Array>
  > => {
    if (signal?.aborted) throw makeAbortError(signal.reason);
    const readPromise = reader.read();
    const needsTimer = timeoutMs !== null && timeoutMs > 0;
    if (!signal && !needsTimer) return readPromise;

    let timer: ReturnType<typeof setTimeout> | null = null;
    let onAbort: (() => void) | null = null;
    const guardPromise = new Promise<never>((_resolve, reject) => {
      if (signal) {
        onAbort = () => reject(makeAbortError(signal.reason));
        signal.addEventListener("abort", onAbort, { once: true });
      }
      if (needsTimer) {
        timer = setTimeout(() => reject(new RequestTimeoutError()), timeoutMs);
      }
    });
    // Prevent unhandled rejection if the losing branch settles later.
    readPromise.catch(() => {});
    guardPromise.catch(() => {});

    try {
      return await Promise.race([readPromise, guardPromise]);
    } finally {
      if (timer !== null) clearTimeout(timer);
      if (signal && onAbort) signal.removeEventListener("abort", onAbort);
    }
  };

  const emitFrame = (): StreamFrame | "done" | null => {
    const currentKind = kind;
    const payload = linesBuf.join("\n");
    kind = "message";
    linesBuf = [];
    if (!payload && currentKind === "message") return null;
    if (currentKind === "done") return "done";
    if (currentKind === "error")
      throw decodeStreamErrorFrame(payload || undefined);
    if (currentKind === "retrieval-status") {
      const detail = parseRetrievalStatusPayload(payload);
      if (detail) {
        options?.onRetrievalStatus?.(detail.available);
        options?.onRetrievalDetail?.(detail);
      }
      return null;
    }
    return {
      type: currentKind === "attachment" ? "attachment" : "message",
      data: payload,
    };
  };

  try {
    while (true) {
      const { done, value } = await readNextChunk();
      if (done) break;
      carry += decoder.decode(value, { stream: true });
      const parts = carry.split(/\r?\n/);
      carry = parts.pop() ?? "";
      for (const line of parts) {
        if (!line) {
          const frame = emitFrame();
          if (frame === "done") return;
          if (frame) yield frame;
        } else if (line.startsWith("event:")) {
          kind = line.slice(6).trim();
        } else if (line.startsWith("data:")) {
          linesBuf.push(
            line.startsWith("data: ") ? line.slice(6) : line.slice(5),
          );
        }
      }
    }
    const tail = emitFrame();
    if (tail && tail !== "done") yield tail;
  } finally {
    await reader.cancel().catch(() => {});
  }
}

interface StreamRequestParams {
  sessionId: string;
  messageId?: string;
  responseId?: string;
  expectedStreamId?: string;
  requestId?: string;
  retry?: boolean;
  reasoning?: boolean;
  reasoningEffort?: string;
  modelId?: string;
  toolsConfig?: AIToolsConfig;
  params?: Record<string, unknown>;
}

function buildStreamUrl(
  params: StreamRequestParams,
  endpoint: StreamEndpoint | "stream",
): string {
  const qs = new URLSearchParams();
  const entries: Array<[string, string | undefined]> = [
    ["messageId", params.messageId],
    ["responseId", params.responseId],
    ["expectedStreamId", params.expectedStreamId],
    ["requestId", params.requestId],
    ["retry", params.retry ? "true" : undefined],
    [
      "reasoning",
      !params.reasoningEffort && params.reasoning ? "true" : undefined,
    ],
    ["reasoningEffort", params.reasoningEffort || undefined],
    ["modelId", params.modelId],
    [
      "toolsConfig",
      params.toolsConfig ? JSON.stringify(params.toolsConfig) : undefined,
    ],
    ["params", params.params ? JSON.stringify(params.params) : undefined],
  ];
  for (const [k, v] of entries) {
    if (v !== undefined) qs.set(k, v);
  }
  const route =
    endpoint === StreamEndpoint.StreamObject
      ? "stream-object"
      : endpoint === StreamEndpoint.Workflow
        ? "workflow"
        : "stream";
  return `/api/copilot/chat/${encodeURIComponent(params.sessionId)}/${route}?${qs.toString()}`;
}

/**
 * Compact GraphQL + SSE transport directly targeting Myoxus's Rust Copilot API.
 */
export class CopilotClient {
  private readonly exportCache = new Map<
    string,
    Promise<CopilotGeneratedFile>
  >();

  constructor(
    readonly gql: GqlRunner,
    readonly eventSource?: EventSourceBuilder,
    readonly fetchFile?: FetchLike,
  ) {}

  private isAbort(err: unknown): boolean {
    if (err instanceof Error && err.name === "AbortError") return true;
    const u =
      err instanceof UserFriendlyError ? err : UserFriendlyError.fromAny(err);
    return (
      u.name === "REQUEST_ABORTED" ||
      u.code === "REQUEST_ABORTED" ||
      u.message?.toLowerCase().includes("aborted") === true
    );
  }

  private async exec<Q extends GraphQLQuery, R>(
    query: Q,
    variables: Vars<Q>,
    pick: (data: QueryResponse<Q>) => R,
    opts?: { timeout?: number; signal?: AbortSignal; fallbackOnAbort?: R },
  ): Promise<R> {
    try {
      const data = await this.gql({
        query,
        variables,
        ...(opts?.timeout !== undefined ? { timeout: opts.timeout } : {}),
        ...(opts?.signal ? { signal: opts.signal } : {}),
      } as QueryOptions<Q>);
      return pick(data);
    } catch (err) {
      if (this.isAbort(err)) {
        if (opts && "fallbackOnAbort" in opts) return opts.fallbackOnAbort as R;
        throw makeAbortError(opts?.signal?.reason);
      }
      throw mapCopilotError(err);
    }
  }

  exportMessage(
    messageId: string,
    format: "pdf" | "html",
  ): Promise<CopilotGeneratedFile> {
    const key = `${messageId}:${format}`;
    const inflight = this.exportCache.get(key);
    if (inflight) return inflight;
    const job = this.exec(
      exportCopilotMessageMutation,
      {
        messageId,
        format:
          format === "pdf" ? CopilotExportFormat.PDF : CopilotExportFormat.HTML,
      },
      (d) => d.exportCopilotMessage as CopilotGeneratedFile,
    ).finally(() => this.exportCache.delete(key));
    this.exportCache.set(key, job);
    return job;
  }

  createSession = (options: OptsArg<typeof createCopilotSessionMutation>) =>
    this.exec(
      createCopilotSessionMutation,
      { options },
      (d) => d.createCopilotSession,
    );

  createSessionWithHistory = (
    options: OptsArg<typeof createCopilotSessionWithHistoryMutation>,
  ) =>
    this.exec(
      createCopilotSessionWithHistoryMutation,
      { options },
      (d) => d.createCopilotSessionWithHistory,
    );

  updateSession = (options: OptsArg<typeof updateCopilotSessionMutation>) =>
    this.exec(
      updateCopilotSessionMutation,
      { options },
      (d) => d.updateCopilotSession,
    );

  forkSession = (options: OptsArg<typeof forkCopilotSessionMutation>) =>
    this.exec(
      forkCopilotSessionMutation,
      { options },
      (d) => d.forkCopilotSession,
    );

  createMessage = (
    options: OptsArg<typeof createCopilotMessageMutation>,
    transport?: { timeout?: number; signal?: AbortSignal },
  ) =>
    this.exec(
      createCopilotMessageMutation,
      { options },
      (d) => d.createCopilotMessage,
      transport,
    );

  getSession = (workspaceId: string, sessionId: string) =>
    this.exec(
      getCopilotSessionQuery,
      { workspaceId, sessionId },
      (d) => d.currentUser?.copilot?.chats?.edges?.[0]?.node ?? null,
    );

  getSessions = (
    workspaceId: string,
    pagination: PaginationInput = {},
    docId?: string,
    options?: Vars<typeof getCopilotSessionsQuery>["options"],
    signal?: AbortSignal,
  ) =>
    this.exec(
      getCopilotSessionsQuery,
      { workspaceId, pagination, docId, options },
      (d) => (d.currentUser?.copilot?.chats?.edges ?? []).map((e) => e.node),
      { signal, fallbackOnAbort: [] },
    );

  getRecentSessions = (
    workspaceId: string,
    limit?: number,
    offset?: number,
    signal?: AbortSignal,
  ) =>
    this.exec(
      getCopilotRecentSessionsQuery,
      { workspaceId, limit, offset },
      (d) => ({
        sessions: (d.currentUser?.copilot?.chats?.edges ?? []).map(
          (e) => e.node,
        ),
        hasNextPage:
          d.currentUser?.copilot?.chats?.pageInfo?.hasNextPage ?? false,
      }),
      { signal, fallbackOnAbort: { sessions: [], hasNextPage: false } },
    );

  getHistories = (
    workspaceId: string,
    docId?: string,
    options?: Vars<typeof getCopilotHistoriesQuery>["options"],
    signal?: AbortSignal,
  ) =>
    this.exec(
      getCopilotHistoriesQuery,
      { workspaceId, pagination: {}, docId, options },
      (d) => (d.currentUser?.copilot?.chats?.edges ?? []).map((e) => e.node),
      { signal, fallbackOnAbort: [] },
    );

  getHistoryIds = (
    workspaceId: string,
    docId?: string,
    options?: Vars<typeof getCopilotHistoryIdsQuery>["options"],
    signal?: AbortSignal,
  ) =>
    this.exec(
      getCopilotHistoryIdsQuery,
      { workspaceId, pagination: {}, docId, options },
      (d) => (d.currentUser?.copilot?.chats?.edges ?? []).map((e) => e.node),
      { signal, fallbackOnAbort: [] },
    );

  cleanupSessions = (
    input: Vars<typeof cleanupCopilotSessionMutation>["input"],
  ) =>
    this.exec(
      cleanupCopilotSessionMutation,
      { input },
      (d) => d.cleanupCopilotSession,
    );

  createContext = (workspaceId: string, sessionId: string) =>
    this.exec(
      createCopilotContextMutation,
      { workspaceId, sessionId },
      (d) => d.createCopilotContext,
    );

  listContext = (workspaceId: string, sessionId: string) =>
    this.exec(
      listContextQuery,
      { workspaceId, sessionId },
      (d) => d.currentUser?.copilot?.contexts ?? [],
    );

  listContextObject = (
    workspaceId: string,
    sessionId: string,
    contextId: string,
  ) =>
    this.exec(
      listContextObjectQuery,
      { workspaceId, sessionId, contextId },
      (d) => {
        const ctx = d.currentUser?.copilot?.contexts?.[0];
        return {
          docs: ctx?.docs ?? [],
          files: ctx?.files ?? [],
          blobs: ctx?.blobs ?? [],
          tags: ctx?.tags ?? [],
          collections: ctx?.collections ?? [],
        };
      },
    );

  matchContext = (content: string, contextId?: string, workspaceId?: string) =>
    this.exec(matchContextQuery, { content, contextId, workspaceId }, (d) => ({
      docs: d.currentUser?.copilot?.contexts?.[0]?.matchWorkspaceDocs,
      files: d.currentUser?.copilot?.contexts?.[0]?.matchFiles,
    }));

  addContextDoc = (options: OptsArg<typeof addContextDocMutation>) =>
    this.exec(addContextDocMutation, { options }, (d) => d.addContextDoc);

  removeContextDoc = (options: OptsArg<typeof removeContextDocMutation>) =>
    this.exec(removeContextDocMutation, { options }, (d) => d.removeContextDoc);

  addContextBlob = (options: OptsArg<typeof addContextBlobMutation>) =>
    this.exec(addContextBlobMutation, { options }, (d) => d.addContextBlob);

  removeContextBlob = (options: OptsArg<typeof removeContextBlobMutation>) =>
    this.exec(
      removeContextBlobMutation,
      { options },
      (d) => d.removeContextBlob,
    );

  addContextFile = (
    content: File,
    options: OptsArg<typeof addContextFileMutation>,
  ) =>
    this.exec(
      addContextFileMutation,
      { content, options },
      (d) => d.addContextFile,
    );

  removeContextFile = (options: OptsArg<typeof removeContextFileMutation>) =>
    this.exec(
      removeContextFileMutation,
      { options },
      (d) => d.removeContextFile,
    );

  retryContextFile = (options: OptsArg<typeof retryContextFileMutation>) =>
    this.exec(retryContextFileMutation, { options }, (d) => d.retryContextFile);

  addContextCategory = (options: OptsArg<typeof addContextCategoryMutation>) =>
    this.exec(
      addContextCategoryMutation,
      { options },
      (d) => d.addContextCategory,
    );

  removeContextCategory = (
    options: OptsArg<typeof removeContextCategoryMutation>,
  ) =>
    this.exec(
      removeContextCategoryMutation,
      { options },
      (d) => d.removeContextCategory,
    );

  applyDocUpdates = (
    workspaceId: string,
    docId: string,
    op: string,
    updates: string,
  ) =>
    this.exec(
      applyDocUpdatesMutation,
      { workspaceId, docId, op, updates },
      (d) => d.applyDocUpdates,
    );

  getEmbeddingStatus = (workspaceId: string) =>
    this.exec(
      getWorkspaceEmbeddingStatusQuery,
      { workspaceId },
      (d) => d.queryWorkspaceEmbeddingStatus,
    );

  chatTextStream(
    params: StreamRequestParams,
    endpoint: StreamEndpoint | "stream" = "stream",
  ): EventSource {
    const url = buildStreamUrl(params, endpoint);
    return this.eventSource
      ? this.eventSource(url, { withCredentials: true })
      : new EventSource(url, { withCredentials: true });
  }

  fetchTextStream(
    params: StreamRequestParams,
    endpoint: StreamEndpoint | "stream" = "stream",
    signal?: AbortSignal,
  ): Promise<Response> {
    const runner =
      this.fetchFile ?? ((u: string, init?: RequestInit) => fetch(u, init));
    return runner(buildStreamUrl(params, endpoint), {
      method: "GET",
      headers: { Accept: "text/event-stream" },
      credentials: "include",
      signal,
    });
  }

  async searchUnsplashImages(options: {
    width: number;
    height: number;
    query: string;
  }): Promise<string[]> {
    const runner =
      this.fetchFile ?? ((u: string, init?: RequestInit) => fetch(u, init));
    const qs = new URLSearchParams();
    if (options.query) qs.set("query", options.query);
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    const res = await runner(`/api/copilot/unsplash/photos${suffix}`);
    if (!res.ok) return [];
    const data = (await res.json()) as
      | {
          results?: Array<{ urls?: { regular?: string } }>;
          urls?: unknown;
        }
      | string[];
    if (!Array.isArray(data) && Array.isArray(data?.results)) {
      const dpr = String(
        typeof window !== "undefined" ? (window.devicePixelRatio ?? 2) : 2,
      );
      const out: string[] = [];
      for (const item of data.results) {
        const regular = item?.urls?.regular;
        if (typeof regular !== "string" || !regular) continue;
        try {
          const url = new URL(regular);
          url.searchParams.set("fit", "crop");
          url.searchParams.set("crop", "edges");
          url.searchParams.set("dpr", dpr);
          url.searchParams.set("w", String(options.width));
          url.searchParams.set("h", String(options.height));
          out.push(url.toString());
        } catch {
          out.push(regular);
        }
      }
      return out;
    }
    const list = Array.isArray(data) ? data : data?.urls;
    return Array.isArray(list)
      ? list.filter((u): u is string => typeof u === "string")
      : [];
  }
}

export interface TextGenerationOptions {
  client: CopilotClient;
  sessionId: string | Promise<string>;
  content?: string;
  attachments?: MessageAttachment[];
  host?: EditorHost;
  persistAttachment?: AttachmentPersister;
  params?: Record<string, unknown>;
  stream?: boolean;
  retry?: boolean;
  reasoning?: boolean;
  reasoningEffort?: string;
  modelId?: string;
  toolsConfig?: AIToolsConfig;
  requestId?: string;
  messageId?: string;
  responseId?: string;
  expectedStreamId?: string;
  timeout?: number;
  streamTimeout?: number | null;
  signal?: AbortSignal;
  endpoint?: StreamEndpoint | "stream";
  onMessageCreated?: (messageId: string) => void | Promise<void>;
  onRetrievalStatus?: (available: boolean) => void;
  onRetrievalDetail?: (detail: VirgultumPresets.RetrievalStatusDetail) => void;
  promptName?: PromptKey;
}

export function textToText(
  options: TextGenerationOptions & { stream: true },
): VirgultumPresets.TextStream;
export function textToText(
  options: TextGenerationOptions & { stream?: false },
): Promise<string>;
export function textToText(
  options: TextGenerationOptions,
): VirgultumPresets.TextStream | Promise<string>;
export function textToText(
  options: TextGenerationOptions,
): VirgultumPresets.TextStream | Promise<string> {
  const {
    client,
    content,
    attachments,
    host,
    persistAttachment,
    params,
    stream = false,
    retry = false,
    reasoning,
    reasoningEffort,
    modelId,
    toolsConfig,
    requestId,
    responseId,
    expectedStreamId,
    timeout = 60_000,
    streamTimeout,
    signal,
    endpoint = "stream",
    onMessageCreated,
    onRetrievalStatus,
    onRetrievalDetail,
  } = options;

  async function* runGenerator(): AsyncIterableIterator<string> {
    if (signal?.aborted) throw makeAbortError(signal.reason);
    const sessionId = await options.sessionId;
    if (signal?.aborted) throw makeAbortError(signal.reason);

    let activeMsgId = options.messageId;
    if (!retry) {
      const resolvedAttachments = await resolveCreateMessageAttachments({
        attachments,
        host,
        persistAttachment,
        signal,
      });
      if (signal?.aborted) throw makeAbortError(signal.reason);

      const createdId = await client.createMessage(
        {
          sessionId,
          content,
          attachments: resolvedAttachments,
          params,
          ...(requestId ? { requestId } : {}),
        },
        { timeout, signal },
      );
      if (signal?.aborted) throw makeAbortError(signal.reason);
      activeMsgId = createdId;
      await onMessageCreated?.(createdId);
      if (signal?.aborted) throw makeAbortError(signal.reason);
    }

    const reqParams: StreamRequestParams = {
      sessionId,
      messageId: activeMsgId,
      responseId,
      expectedStreamId,
      requestId,
      retry,
      reasoning,
      reasoningEffort,
      modelId,
      toolsConfig,
      params,
    };

    const effectiveTimeout =
      streamTimeout === undefined ? timeout : streamTimeout;
    if (
      typeof client.fetchTextStream === "function" &&
      Boolean(client.fetchFile)
    ) {
      const res = await client.fetchTextStream(reqParams, endpoint, signal);
      for await (const frame of streamFetchSse(res, {
        timeout: effectiveTimeout,
        signal,
        onRetrievalStatus,
        onRetrievalDetail,
      })) {
        yield frame.data;
      }
      return;
    }

    const es = client.chatTextStream(reqParams, endpoint);
    for await (const frame of toTextStream(es, {
      timeout: effectiveTimeout,
      signal,
      onRetrievalStatus,
      onRetrievalDetail,
    })) {
      yield frame.data;
    }
  }

  if (stream) {
    return {
      [Symbol.asyncIterator]() {
        return runGenerator();
      },
    };
  }

  return (async () => {
    let text = "";
    for await (const chunk of runGenerator()) text += chunk;
    return text;
  })();
}
