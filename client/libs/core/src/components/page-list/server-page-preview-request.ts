// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DocumentExcerptDocument } from "@myoxus/ui-facade";

import type { Server } from "../../modules/server/entities/server";
import type { ServerConfig } from "../../modules/server/types";

export type PagePreviewExcerptResult =
  | {
      state: "ready";
      excerpt: DocumentExcerptDocument;
      revision: string | null;
    }
  | { state: "empty" | "unsupported" | "failed" | "unavailable" };

type RawExcerptBatchItem = {
  status?: unknown;
  revision?: unknown;
  excerpt?: unknown;
};

type RawExcerptBatchResponse = {
  items?: Record<string, RawExcerptBatchItem>;
};

const MAX_BATCH_SIZE = 64;
const BATCH_COALESCE_MS = 12;
const MAX_CLIENT_CACHE_ENTRIES = 500;

type Waiter = {
  signal: AbortSignal;
  resolve: (result: PagePreviewExcerptResult) => void;
  reject: (reason: unknown) => void;
  onAbort: () => void;
};

type PendingBatch = {
  timer: ReturnType<typeof setTimeout> | null;
  policy: NonNullable<ServerConfig["preview"]>;
  docWaiters: Map<string, Set<Waiter>>;
};

const serverBatches = new WeakMap<Server, Map<string, PendingBatch>>();
const clientExcerptCaches = new WeakMap<
  Server,
  Map<string, PagePreviewExcerptResult>
>();

export function buildPreviewExcerptCacheKey(parts: {
  accountId: string;
  workspaceId: string;
  docId: string;
  updatedAt: number | null | undefined;
  revision: number;
}): string {
  return `${parts.accountId}\0${parts.workspaceId}\0${parts.docId}\0${parts.updatedAt ?? ""}\0${parts.revision}`;
}

export function getCachedPagePreviewExcerpt(
  server: Server,
  cacheKey: string,
): PagePreviewExcerptResult | undefined {
  const cache = clientExcerptCaches.get(server);
  if (!cache) return undefined;
  const hit = cache.get(cacheKey);
  if (!hit) return undefined;
  // Promote to MRU.
  cache.delete(cacheKey);
  cache.set(cacheKey, hit);
  return hit;
}

export function setCachedPagePreviewExcerpt(
  server: Server,
  cacheKey: string,
  result: PagePreviewExcerptResult,
): void {
  if (result.state === "failed") return;
  let cache = clientExcerptCaches.get(server);
  if (!cache) {
    cache = new Map();
    clientExcerptCaches.set(server, cache);
  }
  if (cache.has(cacheKey)) {
    cache.delete(cacheKey);
  } else if (cache.size >= MAX_CLIENT_CACHE_ENTRIES) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(cacheKey, result);
}

function isExcerptDocument(value: unknown): value is DocumentExcerptDocument {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.title === "string" &&
    Array.isArray(candidate.blocks) &&
    typeof candidate.partial === "boolean" &&
    typeof candidate.truncated === "boolean"
  );
}

function parseBatchItem(
  item: RawExcerptBatchItem | undefined,
): PagePreviewExcerptResult {
  if (!item || typeof item !== "object") return { state: "failed" };
  switch (item.status) {
    case "ready":
      if (!isExcerptDocument(item.excerpt)) return { state: "failed" };
      return {
        state: "ready",
        excerpt: item.excerpt,
        revision: typeof item.revision === "string" ? item.revision : null,
      };
    case "empty":
      return { state: "empty" };
    case "unsupported":
      return { state: "unsupported" };
    case "unavailable":
      return { state: "unavailable" };
    default:
      return { state: "failed" };
  }
}

function delay(ms: number, signal: AbortSignal): Promise<void> {
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const abort = () => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", abort);
      resolve();
    }, ms);
    signal.addEventListener("abort", abort, { once: true });
  });
}

async function fetchExcerptBatch(
  server: Server,
  workspaceId: string,
  docIds: string[],
  policy: NonNullable<ServerConfig["preview"]>,
  signal: AbortSignal,
): Promise<Map<string, PagePreviewExcerptResult>> {
  const timeout = new AbortController();
  const timer = setTimeout(
    () => timeout.abort(new Error("Preview timed out")),
    policy.requestTimeoutMs,
  );
  const operationSignal = AbortSignal.any([signal, timeout.signal]);
  try {
    for (let attempt = 0; ; attempt++) {
      const response = await server.fetch(
        `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/preview-excerpts`,
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ docIds }),
          signal: operationSignal,
          credentials: "include",
          cache: "no-store",
          timeout: 0,
          throwOnHttpError: false,
        },
      );
      if ([401, 403, 404].includes(response.status)) {
        return new Map(docIds.map((id) => [id, { state: "unavailable" }]));
      }
      if (response.ok) {
        const body = (await response.json()) as RawExcerptBatchResponse;
        const rawItems =
          body && typeof body === "object" && body.items ? body.items : {};
        return new Map(docIds.map((id) => [id, parseBatchItem(rawItems[id])]));
      }
      if (
        ![409, 429, 503].includes(response.status) ||
        attempt >= policy.retryCount
      ) {
        return new Map(docIds.map((id) => [id, { state: "failed" }]));
      }
      const seconds = Number(response.headers.get("retry-after") ?? 0);
      await delay(
        Number.isFinite(seconds) && seconds > 0 ? seconds * 1000 : 0,
        operationSignal,
      );
    }
  } finally {
    clearTimeout(timer);
  }
}

function dispatchChunk(
  server: Server,
  workspaceId: string,
  entries: Array<[string, Set<Waiter>]>,
  policy: NonNullable<ServerConfig["preview"]>,
) {
  const docIds = entries.map(([docId]) => docId);
  const batchController = new AbortController();
  const activeWaiters = new Set<Waiter>();

  for (const [, waiters] of entries) {
    for (const waiter of waiters) {
      waiter.signal.removeEventListener("abort", waiter.onAbort);
      if (waiter.signal.aborted) {
        waiters.delete(waiter);
        waiter.reject(waiter.signal.reason);
        continue;
      }
      activeWaiters.add(waiter);
      const onFlightAbort = () => {
        activeWaiters.delete(waiter);
        waiters.delete(waiter);
        waiter.reject(waiter.signal.reason);
        if (activeWaiters.size === 0) {
          batchController.abort(waiter.signal.reason);
        }
      };
      waiter.onAbort = onFlightAbort;
      waiter.signal.addEventListener("abort", onFlightAbort, { once: true });
    }
  }

  if (activeWaiters.size === 0) return;

  void fetchExcerptBatch(
    server,
    workspaceId,
    docIds,
    policy,
    batchController.signal,
  ).then(
    (results) => {
      for (const [docId, waiters] of entries) {
        const result = results.get(docId) ?? { state: "failed" as const };
        for (const waiter of waiters) {
          waiter.signal.removeEventListener("abort", waiter.onAbort);
          if (!waiter.signal.aborted) {
            waiter.resolve(result);
          }
        }
      }
    },
    (error: unknown) => {
      for (const [, waiters] of entries) {
        for (const waiter of waiters) {
          waiter.signal.removeEventListener("abort", waiter.onAbort);
          if (!waiter.signal.aborted) {
            waiter.reject(error);
          }
        }
      }
    },
  );
}

function flushBatch(server: Server, workspaceId: string, batch: PendingBatch) {
  if (batch.timer !== null) {
    clearTimeout(batch.timer);
    batch.timer = null;
  }
  const entries = [...batch.docWaiters.entries()].filter(
    ([, waiters]) => waiters.size > 0,
  );
  batch.docWaiters.clear();
  if (entries.length === 0) return;

  for (let offset = 0; offset < entries.length; offset += MAX_BATCH_SIZE) {
    dispatchChunk(
      server,
      workspaceId,
      entries.slice(offset, offset + MAX_BATCH_SIZE),
      batch.policy,
    );
  }
}

/**
 * Coalesces visible document preview requests within a short frame window into
 * one batched POST to `/api/workspaces/{workspaceId}/docs/preview-excerpts`.
 */
export function requestPagePreviewExcerpt(
  server: Server,
  workspaceId: string,
  docId: string,
  policy: NonNullable<ServerConfig["preview"]>,
  signal: AbortSignal,
): Promise<PagePreviewExcerptResult> {
  if (
    !Number.isSafeInteger(policy.retryCount) ||
    policy.retryCount < 0 ||
    !Number.isSafeInteger(policy.requestTimeoutMs) ||
    policy.requestTimeoutMs <= 0
  ) {
    return Promise.resolve({ state: "failed" });
  }
  if (signal.aborted) {
    return Promise.reject(signal.reason);
  }

  let byWorkspace = serverBatches.get(server);
  if (!byWorkspace) {
    byWorkspace = new Map();
    serverBatches.set(server, byWorkspace);
  }
  let batch = byWorkspace.get(workspaceId);
  if (!batch) {
    batch = { timer: null, policy, docWaiters: new Map() };
    byWorkspace.set(workspaceId, batch);
  }
  batch.policy = policy;

  return new Promise<PagePreviewExcerptResult>((resolve, reject) => {
    let waiters = batch.docWaiters.get(docId);
    if (!waiters) {
      waiters = new Set();
      batch.docWaiters.set(docId, waiters);
    }
    const waiter: Waiter = {
      signal,
      resolve,
      reject,
      onAbort() {
        waiters?.delete(waiter);
        if (waiters && waiters.size === 0) {
          batch.docWaiters.delete(docId);
        }
        reject(signal.reason);
      },
    };
    waiters.add(waiter);
    signal.addEventListener("abort", waiter.onAbort, { once: true });

    if (batch.docWaiters.size >= MAX_BATCH_SIZE) {
      flushBatch(server, workspaceId, batch);
    } else if (batch.timer === null) {
      batch.timer = setTimeout(
        () => flushBatch(server, workspaceId, batch),
        BATCH_COALESCE_MS,
      );
    }
  });
}
