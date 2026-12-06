// SPDX-License-Identifier: AGPL-3.0-or-later
import type { MessageCommunicapable } from "@myoxus/infra/op";
import { describe, expect, test, vi } from "vitest";

import { createStorageWorkerPort } from "./storage-worker-bootstrap";

const makePort = (): MessageCommunicapable => ({
  addEventListener: vi.fn(),
  postMessage: vi.fn(),
  removeEventListener: vi.fn(),
});

describe("createStorageWorkerPort", () => {
  test("prefers SharedWorker when available and not disabled", () => {
    const port = makePort();
    const SharedWorkerMock = vi.fn(function SharedWorkerMock() {
      return { port };
    }) as unknown as typeof SharedWorker;
    const WorkerMock = vi.fn() as unknown as typeof Worker;

    const result = createStorageWorkerPort("/storage.worker.js", {
      SharedWorker: SharedWorkerMock,
      Worker: WorkerMock,
      localStorage: { getItem: () => null },
    });

    expect(result).toBe(port);
    expect(SharedWorkerMock).toHaveBeenCalledWith("/storage.worker.js", {
      name: "myoxus-shared-worker",
    });
    expect(WorkerMock).not.toHaveBeenCalled();
  });

  test("uses dedicated Worker when disableSharedWorker=true", () => {
    const dedicated = makePort();
    const SharedWorkerMock = vi.fn() as unknown as typeof SharedWorker;
    const WorkerMock = vi.fn(function WorkerMock() {
      return dedicated;
    }) as unknown as typeof Worker;

    const result = createStorageWorkerPort("/storage.worker.js", {
      SharedWorker: SharedWorkerMock,
      Worker: WorkerMock,
      localStorage: { getItem: () => "true" },
    });

    expect(result).toBe(dedicated);
    expect(SharedWorkerMock).not.toHaveBeenCalled();
    expect(WorkerMock).toHaveBeenCalledWith("/storage.worker.js");
  });

  test("falls back to dedicated Worker when SharedWorker constructor throws", () => {
    const dedicated = makePort();
    const warn = vi.fn();
    const SharedWorkerMock = vi.fn(function SharedWorkerMock() {
      throw new DOMException("Blocked in private context", "SecurityError");
    }) as unknown as typeof SharedWorker;
    const WorkerMock = vi.fn(function WorkerMock() {
      return dedicated;
    }) as unknown as typeof Worker;

    const result = createStorageWorkerPort("/storage.worker.js", {
      SharedWorker: SharedWorkerMock,
      Worker: WorkerMock,
      localStorage: { getItem: () => null },
      warn,
    });

    expect(result).toBe(dedicated);
    expect(warn).toHaveBeenCalledTimes(1);
    expect(WorkerMock).toHaveBeenCalledWith("/storage.worker.js");
  });

  test("tolerates SecurityError from localStorage.getItem", () => {
    const port = makePort();
    const SharedWorkerMock = vi.fn(function SharedWorkerMock() {
      return { port };
    }) as unknown as typeof SharedWorker;

    const result = createStorageWorkerPort("/storage.worker.js", {
      SharedWorker: SharedWorkerMock,
      localStorage: {
        getItem: () => {
          throw new DOMException("Storage disabled", "SecurityError");
        },
      },
    });

    expect(result).toBe(port);
  });

  test("throws an explicit terminating error when neither SharedWorker nor Worker is available", () => {
    expect(() =>
      createStorageWorkerPort("/storage.worker.js", {
        SharedWorker: undefined,
        Worker: undefined,
      }),
    ).toThrow(/Storage worker unavailable/);
  });

  test("throws an explicit terminating error when dedicated Worker also fails", () => {
    const warn = vi.fn();
    const SharedWorkerMock = vi.fn(function SharedWorkerMock() {
      throw new Error("SharedWorker blocked");
    }) as unknown as typeof SharedWorker;
    const WorkerMock = vi.fn(function WorkerMock() {
      throw new Error("Worker blocked");
    }) as unknown as typeof Worker;

    expect(() =>
      createStorageWorkerPort("/storage.worker.js", {
        SharedWorker: SharedWorkerMock,
        Worker: WorkerMock,
        warn,
      }),
    ).toThrow(/Storage worker unavailable/);
  });
});
