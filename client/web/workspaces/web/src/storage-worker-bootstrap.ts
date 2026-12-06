// SPDX-License-Identifier: AGPL-3.0-or-later
import type { MessageCommunicapable } from "@myoxus/infra/op";

export interface StorageWorkerRuntime {
  SharedWorker?: typeof SharedWorker;
  Worker?: typeof Worker;
  localStorage?: Pick<Storage, "getItem">;
  warn?: (message: string, error?: unknown) => void;
}

function isSharedWorkerDisabled(
  storage: Pick<Storage, "getItem"> | undefined,
): boolean {
  if (!storage) return false;
  try {
    return storage.getItem("disableSharedWorker") === "true";
  } catch {
    // Strict private-browsing policies can reject localStorage access.
    return false;
  }
}

/**
 * Creates the storage worker communication port for Browser Web.
 *
 * Prefers `SharedWorker` so tabs on the same origin share one IndexedDB and
 * sync connection, falls back to a dedicated `Worker` when `SharedWorker` is
 * unavailable, explicitly disabled, or rejected by browser policy, and throws
 * an explicit terminating error if neither worker transport can start.
 */
export function createStorageWorkerPort(
  workerUrl: string | URL,
  runtime: StorageWorkerRuntime = globalThis as unknown as StorageWorkerRuntime,
): MessageCommunicapable {
  const warn = runtime.warn ?? console.warn;

  if (runtime.SharedWorker && !isSharedWorkerDisabled(runtime.localStorage)) {
    try {
      const shared = new runtime.SharedWorker(workerUrl, {
        name: "myoxus-shared-worker",
      });
      return shared.port;
    } catch (error) {
      warn(
        "SharedWorker unavailable; falling back to dedicated storage Worker",
        error,
      );
    }
  }

  if (runtime.Worker) {
    try {
      return new runtime.Worker(workerUrl);
    } catch (error) {
      throw new Error(
        "Storage worker unavailable: failed to initialize dedicated Worker after SharedWorker fallback.",
        { cause: error },
      );
    }
  }

  throw new Error(
    "Storage worker unavailable: browser provides neither SharedWorker nor dedicated Worker.",
  );
}
