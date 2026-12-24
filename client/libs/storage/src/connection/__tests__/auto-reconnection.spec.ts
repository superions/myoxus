import { configureAutomaticRetryAdmission } from "@myoxus/infra/retry";
import { expect, test, vitest } from "vitest";

import { AutoReconnectConnection, sanitizeTransportError } from "../connection";

test("does not reconnect when the Browser Web update gate denies the attempt", async () => {
  vitest.useFakeTimers();
  const restore = configureAutomaticRetryAdmission(() => false);

  class TestConnection extends AutoReconnectConnection {
    override retryDelay = 10;
    connectCount = 0;
    override async doConnect() {
      this.connectCount += 1;
      throw new Error("offline");
    }
    override doDisconnect() {}
  }

  const connection = new TestConnection();
  connection.connect();
  await Promise.resolve();
  await Promise.resolve();
  expect(connection.connectCount).toBe(1);

  await vitest.advanceTimersByTimeAsync(10);
  expect(connection.connectCount).toBe(1);
  expect(connection.status).toBe("error");

  restore();
  vitest.useRealTimers();
});

test("connect and disconnect", async () => {
  class TestConnection extends AutoReconnectConnection<{
    disconnect: () => void;
  }> {
    connectCount = 0;
    abortCount = 0;
    disconnectCount = 0;
    notListenAbort = false;
    override async doConnect(signal?: AbortSignal) {
      this.connectCount++;
      return new Promise<{ disconnect: () => void }>((resolve, reject) => {
        setTimeout(() => {
          resolve({
            disconnect: () => {
              this.disconnectCount++;
            },
          });
        }, 300);
        if (!this.notListenAbort) {
          signal?.addEventListener("abort", (reason) => {
            reject(reason);
          });
        }
      }).catch((err) => {
        this.abortCount++;
        throw err;
      });
    }
    override doDisconnect(t: { disconnect: () => void }) {
      return t.disconnect();
    }
  }

  const connection = new TestConnection();
  connection.connect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(1);
    expect(connection.disconnectCount).toBe(0);
    expect(connection.abortCount).toBe(0);
    expect(connection.status).toBe("connected");
  });

  connection.disconnect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(1);
    expect(connection.disconnectCount).toBe(1);
    expect(connection.abortCount).toBe(0);
    expect(connection.status).toBe("closed");
  });

  // connect twice
  connection.connect();
  connection.connect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(2);
    expect(connection.disconnectCount).toBe(1);
    expect(connection.abortCount).toBe(0);
    expect(connection.status).toBe("connected");
  });

  connection.disconnect();
  connection.disconnect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(2);
    expect(connection.disconnectCount).toBe(2);
    expect(connection.abortCount).toBe(0);
    expect(connection.status).toBe("closed");
  });

  // calling connect disconnect consecutively, the previous connect call will be aborted.
  connection.connect();
  connection.disconnect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(3);
    expect(connection.disconnectCount).toBe(2);
    expect(connection.abortCount).toBe(1);
    expect(connection.status).toBe("closed");
  });

  connection.connect();
  connection.disconnect();
  connection.connect();
  connection.disconnect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(5);
    expect(connection.disconnectCount).toBe(2);
    expect(connection.abortCount).toBe(3);
    expect(connection.status).toBe("closed");
  });

  // if connection is not listening to abort event, disconnect will be called
  connection.notListenAbort = true;
  connection.connect();
  connection.disconnect();
  connection.connect();
  connection.disconnect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(7);
    expect(connection.disconnectCount).toBe(4);
    expect(connection.abortCount).toBe(3);
    expect(connection.status).toBe("closed");
  });
});

test("retry when connect failed", async () => {
  class TestConnection extends AutoReconnectConnection {
    override retryDelay = 300;
    connectCount = 0;
    override async doConnect() {
      this.connectCount++;
      if (this.connectCount === 3) {
        return { hello: "world" };
      }
      throw new Error("not connected, count: " + this.connectCount);
    }
    override doDisconnect() {
      return Promise.resolve();
    }
  }

  const connection = new TestConnection();
  connection.connect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(1);
    expect(connection.status).toBe("error");
    expect(connection.error?.message).toContain("not connected, count: 1");
  });

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(2);
    expect(connection.status).toBe("error");
    expect(connection.error?.message).toBe("not connected, count: 2");
  });

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(3);
    expect(connection.status).toBe("connected");
    expect(connection.error).toBeUndefined();
  });
});

test("retry when error", async () => {
  class TestConnection extends AutoReconnectConnection {
    override retryDelay = 300;
    connectCount = 0;
    disconnectCount = 0;
    override async doConnect() {
      this.connectCount++;
      return {
        hello: "world",
      };
    }
    override doDisconnect(conn: any) {
      this.disconnectCount++;
      expect(conn).toEqual({
        hello: "world",
      });
    }
    triggerError(error: Error) {
      this.error = error;
    }
  }

  const connection = new TestConnection();
  connection.connect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(1);
    expect(connection.status).toBe("connected");
  });

  connection.triggerError(new Error("test error"));

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(1);
    expect(connection.disconnectCount).toBe(1);
    expect(connection.status).toBe("error");
    expect(connection.error?.message).toBe("test error");
  });

  // waitfor reconnect
  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(2);
    expect(connection.disconnectCount).toBe(1);
    expect(connection.status).toBe("connected");
    expect(connection.error).toBeUndefined();
  });

  // do not reconnect if the connection is closed
  connection.disconnect();
  connection.triggerError(new Error("test error2"));
  await new Promise((resolve) => setTimeout(resolve, 1000));
  expect(connection.connectCount).toBe(2);
  expect(connection.status).toBe("closed");
});

test("connecting timeout", async () => {
  class TestConnection extends AutoReconnectConnection {
    override connectingTimeout = 150;
    override retryDelay = 150;
    connectCount = 0;
    disconnectCount = 0;
    override async doConnect() {
      this.connectCount++;
      if (this.connectCount === 3) {
        return { foo: "bar" };
      }
      await new Promise((resolve) => setTimeout(resolve, 300));
      throw new Error("not connected, count: " + this.connectCount);
    }
    override doDisconnect(conn: any) {
      this.disconnectCount++;
      expect(conn).toEqual({
        foo: "bar",
      });
    }
    triggerError(error: Error) {
      this.error = error;
    }
  }

  const connection = new TestConnection();
  connection.connect();

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(1);
    expect(connection.disconnectCount).toBe(0);
    expect(connection.status).toBe("error");
    expect(connection.error?.message).toBe("connecting timeout");
  });

  // wait for reconnect
  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(2);
    expect(connection.disconnectCount).toBe(0);
    expect(connection.status).toBe("connecting");
    expect(connection.error?.message).toBe("connecting timeout");
  });

  // trigger error while connecting
  connection.triggerError(new Error("test error2"));
  connection.triggerError(new Error("test error2"));

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(2);
    expect(connection.disconnectCount).toBe(0);
    expect(connection.status).toBe("error");
    expect(connection.error?.message).toBe("test error2");
  });

  // wait for reconnect
  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(3);
    expect(connection.disconnectCount).toBe(0);
    expect(connection.status).toBe("connected");
    expect(connection.error).toBeUndefined();
  });

  // trigger error after connected
  connection.triggerError(new Error("test error3"));

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(3);
    expect(connection.disconnectCount).toBe(1); // previous connect is disconnected
    expect(connection.status).toBe("error");
    expect(connection.error?.message).toBe("test error3");
  });

  // reconnect and timeout again
  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(4);
  });
  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(4);
    expect(connection.disconnectCount).toBe(1);
    expect(connection.status).toBe("error");
    expect(connection.error?.message).toBe("connecting timeout");
  });

  await vitest.waitFor(() => {
    expect(connection.connectCount).toBe(5);
  });

  connection.disconnect();

  await new Promise((resolve) => setTimeout(resolve, 1000));

  // no reconnect after disconnect
  expect(connection.connectCount).toBe(5);
  expect(connection.status).toBe("closed");
});

test("emits structured transport phases for auth_required halt, transient retry, and explicit reconnect", async () => {
  vitest.useFakeTimers();
  try {
    class StructuredConnection extends AutoReconnectConnection {
      override retryDelay = 10_000;
      connectCount = 0;
      nextError: Error | null = null;

      override async doConnect() {
        this.connectCount++;
        if (this.nextError) {
          const err = this.nextError;
          this.nextError = null;
          throw err;
        }
        return { ok: true };
      }

      override doDisconnect() {}

      protected override isRetriableError(error?: Error): boolean {
        return !(error?.message ?? "").includes("AUTHENTICATION_REQUIRED");
      }

      protected override classifyNonRetriableError(
        error?: Error,
      ): "auth_required" | "error" {
        return (error?.message ?? "").includes("AUTHENTICATION_REQUIRED")
          ? "auth_required"
          : "error";
      }

      triggerError(error: Error) {
        this.error = error;
      }
    }

    const connection = new StructuredConnection();
    const observed: Array<{ phase: string; retryAttempt: number }> = [];
    const unsubscribe = connection.onTransportStateChanged((state) => {
      observed.push({ phase: state.phase, retryAttempt: state.retryAttempt });
    });

    connection.connect();
    await Promise.resolve();
    await Promise.resolve();
    expect(connection.transportState).toEqual({
      phase: "connected",
      retryAttempt: 0,
      errorMessage: null,
    });

    // Transient disconnect enters reconnecting with retryAttempt=1 and schedules backoff.
    connection.nextError = new Error("transport close Bearer secret123");
    connection.triggerError(new Error("transport close"));
    expect(connection.transportState.phase).toBe("reconnecting");
    expect(connection.transportState.retryAttempt).toBe(1);

    // Explicit reconnect() bypasses the 10s backoff timer immediately.
    connection.reconnect();
    await Promise.resolve();
    await Promise.resolve();
    expect(connection.connectCount).toBe(2);
    expect(connection.transportState.phase).toBe("reconnecting");
    expect(connection.transportState.retryAttempt).toBe(2);
    expect(connection.transportState.errorMessage).not.toContain("secret123");

    // Permanent AUTHENTICATION_REQUIRED error halts automatic retries cleanly.
    connection.nextError = new Error("AUTHENTICATION_REQUIRED");
    connection.reconnect();
    await Promise.resolve();
    await Promise.resolve();
    expect(connection.transportState.phase).toBe("auth_required");
    const countWhileHalted = connection.connectCount;
    await vitest.advanceTimersByTimeAsync(60_000);
    expect(connection.connectCount).toBe(countWhileHalted);

    // Explicit reconnect() recovers from halted auth_required once session is valid again.
    connection.reconnect();
    await Promise.resolve();
    await Promise.resolve();
    expect(connection.transportState).toEqual({
      phase: "connected",
      retryAttempt: 0,
      errorMessage: null,
    });
    expect(observed.some((entry) => entry.phase === "auth_required")).toBe(
      true,
    );

    unsubscribe();
    connection.disconnect();
  } finally {
    vitest.useRealTimers();
  }
});

test("sanitizeTransportError redacts bearer, cookies, session tokens, passwords, and secrets", () => {
  expect(
    sanitizeTransportError(
      new Error(
        "Auth failed Set-Cookie: myoxus_session=abc123; Path=/; HttpOnly\nnext line",
      ),
    ),
  ).toBe("Auth failed [redacted]\nnext line");
  expect(
    sanitizeTransportError(
      new Error("Cookie: affine_session=foo; myoxus_session=bar; other=1"),
    ),
  ).toBe("[redacted]");
  expect(
    sanitizeTransportError(
      new Error(
        "affine_session=s1 myoxus_session=s2 session_id=s3 password=pw secret=shh Basic dXNlcjpwdw==",
      ),
    ),
  ).toBe("[redacted] [redacted] [redacted] [redacted] [redacted] [redacted]");
  expect(
    sanitizeTransportError(
      new Error(
        "access_token=at1 refresh_token=rt2 myoxus_csrf_token=ct3 client_secret=cs4 api_key=ak5",
      ),
    ),
  ).toBe("[redacted] [redacted] [redacted] [redacted] [redacted]");
});

test("guards permanent auth_required against late retriable errors, avoids offline oscillation, and resets on disconnect", async () => {
  vitest.useFakeTimers();
  let allowRetry = true;
  const restoreRetry = configureAutomaticRetryAdmission(() => allowRetry);
  const originalNavigator = globalThis.navigator;
  const originalAddEventListener = globalThis.addEventListener;
  const originalRemoveEventListener = globalThis.removeEventListener;
  const eventTarget = new EventTarget();
  let onlineFlag = true;
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      get onLine() {
        return onlineFlag;
      },
    },
  });
  Object.defineProperty(globalThis, "addEventListener", {
    configurable: true,
    value: eventTarget.addEventListener.bind(eventTarget),
  });
  Object.defineProperty(globalThis, "removeEventListener", {
    configurable: true,
    value: eventTarget.removeEventListener.bind(eventTarget),
  });

  try {
    class EdgeConnection extends AutoReconnectConnection {
      override retryDelay = 100;
      connectCount = 0;
      nextError: Error | null = null;

      override async doConnect() {
        this.connectCount++;
        if (this.nextError) {
          const err = this.nextError;
          this.nextError = null;
          throw err;
        }
        return { ok: true };
      }
      override doDisconnect() {}
      protected override isRetriableError(error?: Error): boolean {
        return !(error?.message ?? "").includes("AUTHENTICATION_REQUIRED");
      }
      protected override classifyNonRetriableError(
        error?: Error,
      ): "auth_required" | "error" {
        return (error?.message ?? "").includes("AUTHENTICATION_REQUIRED")
          ? "auth_required"
          : "error";
      }
      triggerError(error: Error) {
        this.error = error;
      }
    }

    const conn = new EdgeConnection();
    const phases: string[] = [];
    const off = conn.onTransportStateChanged((s) => phases.push(s.phase));

    conn.connect();
    await Promise.resolve();
    await Promise.resolve();
    expect(conn.transportState.phase).toBe("connected");

    // Permanent auth_required must NOT be overwritten by a late retriable error.
    conn.triggerError(new Error("AUTHENTICATION_REQUIRED"));
    expect(conn.transportState.phase).toBe("auth_required");
    conn.triggerError(new Error("transport close"));
    expect(conn.transportState.phase).toBe("auth_required");
    await vitest.advanceTimersByTimeAsync(1_000);
    expect(conn.connectCount).toBe(1);

    // Recover, then drop while browser is offline: retry attempt while offline
    // must stay in "offline" without oscillating to "reconnecting".
    conn.reconnect();
    await Promise.resolve();
    await Promise.resolve();
    expect(conn.transportState.phase).toBe("connected");

    phases.length = 0;
    onlineFlag = false;
    conn.nextError = new Error("offline drop");
    conn.triggerError(new Error("offline drop"));
    await vitest.advanceTimersByTimeAsync(100);
    await Promise.resolve();
    await Promise.resolve();
    expect(phases).not.toContain("reconnecting");
    expect(conn.transportState.phase).toBe("offline");

    // When retry admission denies once, browser "online" recovers cleanly once gate opens.
    allowRetry = false;
    onlineFlag = true;
    await vitest.advanceTimersByTimeAsync(100);
    expect(conn.transportState.phase).toBe("error");
    const countBeforeOnline = conn.connectCount;

    allowRetry = true;
    eventTarget.dispatchEvent(new Event("online"));
    await Promise.resolve();
    await Promise.resolve();
    expect(conn.connectCount).toBe(countBeforeOnline + 1);
    expect(conn.transportState.phase).toBe("connected");

    // Full disconnect resets hasConnectedOnce and stale _error.
    conn.triggerError(new Error("stale err"));
    conn.disconnect();
    expect(conn.error).toBeUndefined();
    conn.nextError = null;
    phases.length = 0;
    conn.connect();
    expect(phases[0]).toBe("connecting");
    await Promise.resolve();
    await Promise.resolve();

    off();
    conn.disconnect();
  } finally {
    restoreRetry();
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      value: originalNavigator,
    });
    Object.defineProperty(globalThis, "addEventListener", {
      configurable: true,
      value: originalAddEventListener,
    });
    Object.defineProperty(globalThis, "removeEventListener", {
      configurable: true,
      value: originalRemoveEventListener,
    });
    vitest.useRealTimers();
  }
});
