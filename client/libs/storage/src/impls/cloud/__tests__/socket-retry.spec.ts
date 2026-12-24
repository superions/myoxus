import { describe, expect, test, vi } from "vitest";

import {
  connectionRetryDelay,
  isSocketAuthRequiredError,
  normalizeSocketConnectError,
  SocketConnection,
} from "../socket";

describe("Socket.IO connection retry contract", () => {
  test("classifies authentication-required errors by code and message", () => {
    expect(
      isSocketAuthRequiredError(new Error("AUTHENTICATION_REQUIRED")),
    ).toBe(true);
    expect(isSocketAuthRequiredError(new Error("You must sign in first"))).toBe(
      true,
    );
    expect(
      isSocketAuthRequiredError(
        Object.assign(new Error("session expired"), {
          code: "AUTHENTICATION_REQUIRED",
        }),
      ),
    ).toBe(true);
    expect(isSocketAuthRequiredError(new Error("transport close"))).toBe(false);
  });

  test("normalizes typed admission errors without changing legacy errors", () => {
    const admission = normalizeSocketConnectError(
      new Error('{"code":"rate_limited","retryAfterMs":1250}'),
    );
    expect(admission.code).toBe("rate_limited");
    expect(admission.retryAfterMs).toBe(1250);

    const legacy = new Error("AUTHENTICATION_REQUIRED");
    expect(normalizeSocketConnectError(legacy)).toBe(legacy);
    expect(normalizeSocketConnectError(legacy).retryAfterMs).toBeUndefined();
  });

  test("rejects malformed retry values and caps untrusted server floors", () => {
    expect(
      normalizeSocketConnectError(
        new Error('{"code":"rate_limited","retryAfterMs":-1}'),
      ).retryAfterMs,
    ).toBeUndefined();
    expect(
      normalizeSocketConnectError(
        new Error('{"code":"temporarily_unavailable","retryAfterMs":999999}'),
      ).retryAfterMs,
    ).toBe(60_000);
  });

  test("keeps exponential jitter and never retries below the server floor", () => {
    expect(connectionRetryDelay(0, undefined, () => 0)).toBe(800);
    expect(connectionRetryDelay(3, undefined, () => 0.5)).toBe(8_000);
    expect(connectionRetryDelay(0, 10_000, () => 0)).toBe(10_000);
    expect(connectionRetryDelay(0, 10_000, () => 0.5)).toBe(11_000);
    expect(connectionRetryDelay(20, 60_000, () => 1)).toBe(72_000);
  });

  test("reportAuthRequired force-disconnects shared socket and halts sibling connections (doc + awareness)", async () => {
    const endpoint = `http://auth-halt-${Date.now()}.local`;
    const docConn = new SocketConnection(endpoint, true);
    const awarenessConn = new SocketConnection(endpoint, true);

    // Replace the shared underlying Socket.IO client with a lightweight fake
    // that mirrors synchronous connect/disconnect semantics.
    const listeners = new Map<string, Set<(...args: any[]) => void>>();
    const emitLocal = (event: string, ...args: any[]) => {
      for (const cb of Array.from(listeners.get(event) ?? [])) {
        cb(...args);
      }
    };
    let connectCalls = 0;
    let disconnectCalls = 0;
    const fakeSocket = {
      connected: false,
      connect: vi.fn(() => {
        connectCalls += 1;
        if (!fakeSocket.connected) {
          fakeSocket.connected = true;
          queueMicrotask(() => emitLocal("connect"));
        }
      }),
      disconnect: vi.fn(() => {
        disconnectCalls += 1;
        if (fakeSocket.connected) {
          fakeSocket.connected = false;
          emitLocal("disconnect", "io client disconnect");
        }
      }),
      on: vi.fn((event: string, cb: (...args: any[]) => void) => {
        const set = listeners.get(event) ?? new Set();
        set.add(cb);
        listeners.set(event, set);
      }),
      once: vi.fn((event: string, cb: (...args: any[]) => void) => {
        const wrapped = (...args: any[]) => {
          fakeSocket.off(event, wrapped);
          cb(...args);
        };
        fakeSocket.on(event, wrapped);
      }),
      off: vi.fn((event: string, cb: (...args: any[]) => void) => {
        listeners.get(event)?.delete(cb);
      }),
      emit: vi.fn(),
    };
    docConn.manager.socket = fakeSocket as any;
    expect(awarenessConn.manager).toBe(docConn.manager);

    docConn.connect();
    awarenessConn.connect();
    await Promise.all([
      docConn.waitForConnected(),
      awarenessConn.waitForConnected(),
    ]);
    expect(docConn.manager.refCount).toBe(2);
    expect(fakeSocket.connected).toBe(true);

    // Triggering auth_required on docConn must halt BOTH connections and close
    // the shared socket even though awarenessConn was holding a reference.
    docConn.reportAuthRequired(new Error("AUTHENTICATION_REQUIRED"));
    expect(docConn.transportState.phase).toBe("auth_required");
    expect(awarenessConn.transportState.phase).toBe("auth_required");
    expect(docConn.manager.refCount).toBe(0);
    expect(fakeSocket.connected).toBe(false);
    expect(disconnectCalls).toBeGreaterThanOrEqual(1);

    // Subsequent reconnect opens a genuinely fresh handshake instead of reusing a stale socket.
    const connectsBefore = connectCalls;
    docConn.reconnect();
    await docConn.waitForConnected();
    expect(connectCalls).toBeGreaterThan(connectsBefore);
    expect(docConn.transportState.phase).toBe("connected");

    docConn.disconnect(true);
    awarenessConn.disconnect(true);
  });
});
