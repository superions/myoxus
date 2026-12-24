import { DebugLogger } from "@myoxus/debug";
import { reserveAutomaticRetry } from "@myoxus/infra/retry";
import { subscribeSynchronousEvents } from "@myoxus/infra/utils";
import { Subject } from "rxjs";

import { MANUALLY_STOP } from "../utils/throw-if-aborted";

const logger = new DebugLogger("myoxus:storage:connection");

export type ConnectionStatus =
  "idle" | "connecting" | "connected" | "error" | "closed";

export type TransportConnectionPhase =
  | "connected"
  | "connecting"
  | "reconnecting"
  | "offline"
  | "auth_required"
  | "error";

export interface TransportConnectionState {
  readonly phase: TransportConnectionPhase;
  /** Number of reconnect attempts started in the current disconnect cycle (0 when connected). */
  readonly retryAttempt: number;
  /** Safe, non-secret diagnostic summary (never contains cookies or tokens). */
  readonly errorMessage: string | null;
}

export const CONNECTED_TRANSPORT_STATE: TransportConnectionState = {
  phase: "connected",
  retryAttempt: 0,
  errorMessage: null,
};

export function sameTransportConnectionState(
  a: TransportConnectionState,
  b: TransportConnectionState,
): boolean {
  return (
    a.phase === b.phase &&
    a.retryAttempt === b.retryAttempt &&
    a.errorMessage === b.errorMessage
  );
}

function isBrowserOffline(): boolean {
  return (
    typeof navigator !== "undefined" &&
    typeof navigator.onLine === "boolean" &&
    navigator.onLine === false
  );
}

export function sanitizeTransportError(error?: Error): string | null {
  const raw = error?.message?.trim();
  if (!raw) return null;
  // Strip credentials, session cookies, and full Cookie/Set-Cookie headers defensively before crossing worker IPC.
  const cleaned = raw
    .replace(/\b(?:Bearer|Basic)\s+\S+/gi, "[redacted]")
    .replace(/\b(?:set-)?cookie\s*:\s*[^\r\n]+/gi, "[redacted]")
    .replace(
      /\b[a-z0-9_-]*(?:session(?:_id)?|cookie|token|authorization|password|secret|api[_-]?key)\s*[:=]\s*[^\s;,&]+/gi,
      "[redacted]",
    );
  return cleaned.slice(0, 160);
}

export interface Connection<T = any> {
  readonly status: ConnectionStatus;
  readonly error?: Error;
  readonly inner: T;
  readonly transportState?: TransportConnectionState;
  connect(): void;
  disconnect(): void;
  reconnect?(): void;
  waitForConnected(signal?: AbortSignal): Promise<void>;
  onStatusChanged(
    cb: (status: ConnectionStatus, error?: Error) => void,
  ): () => void;
  onTransportStateChanged?(
    cb: (state: TransportConnectionState) => void,
  ): () => void;
}

export abstract class AutoReconnectConnection<
  T = any,
> implements Connection<T> {
  private readonly statusChanges = new Subject<[ConnectionStatus, Error?]>();
  private readonly transportStateChanges =
    new Subject<TransportConnectionState>();
  private _inner: T | undefined = undefined;
  private _status: ConnectionStatus = "idle";
  private _error: Error | undefined = undefined;
  private _transportState: TransportConnectionState = {
    phase: "connecting",
    retryAttempt: 0,
    errorMessage: null,
  };
  private hasConnectedOnce = false;
  private permanentlyHalted = false;
  private onlineListenersAttached = false;
  retryDelay = 3000;
  connectingTimeout = 15000;
  protected retryAttempt = 0;
  private refCount = 0;
  private connectingAbort?: AbortController;
  private reconnectingAbort?: AbortController;

  constructor() {}

  get shareId(): string | undefined {
    return undefined;
  }

  get maybeConnection() {
    return this._inner;
  }

  get inner(): T {
    if (this._inner === undefined) {
      throw new Error(
        `Connection ${this.constructor.name} has not been established.`,
      );
    }

    return this._inner;
  }

  get status() {
    return this._status;
  }

  get error() {
    return this._error;
  }

  get transportState(): TransportConnectionState {
    return this._transportState;
  }

  protected set error(error: Error | undefined) {
    this.handleError(error);
  }

  private emitTransportState(next: TransportConnectionState) {
    if (sameTransportConnectionState(this._transportState, next)) {
      return;
    }
    this._transportState = next;
    this.transportStateChanges.next(next);
  }

  private readonly handleBrowserOffline = () => {
    if (
      this.status !== "closed" &&
      this.status !== "connected" &&
      !this.permanentlyHalted
    ) {
      this.emitTransportState({
        phase: "offline",
        retryAttempt: this.retryAttempt,
        errorMessage: this._transportState.errorMessage,
      });
    }
  };

  private readonly handleBrowserOnline = () => {
    if (
      this.refCount > 0 &&
      this.status === "error" &&
      !this.permanentlyHalted &&
      reserveAutomaticRetry("connection")
    ) {
      this.reconnect();
    }
  };

  private attachOnlineListeners() {
    if (
      this.onlineListenersAttached ||
      typeof globalThis.addEventListener !== "function"
    ) {
      return;
    }
    globalThis.addEventListener("offline", this.handleBrowserOffline);
    globalThis.addEventListener("online", this.handleBrowserOnline);
    this.onlineListenersAttached = true;
  }

  private detachOnlineListeners() {
    if (
      !this.onlineListenersAttached ||
      typeof globalThis.removeEventListener !== "function"
    ) {
      return;
    }
    globalThis.removeEventListener("offline", this.handleBrowserOffline);
    globalThis.removeEventListener("online", this.handleBrowserOnline);
    this.onlineListenersAttached = false;
  }

  private setStatus(status: ConnectionStatus, error?: Error) {
    const shouldEmit = status !== this._status || error !== this._error;
    this._status = status;
    // we only clear-up error when status is connected
    if (error || status === "connected") {
      this._error = error;
    }
    if (shouldEmit) {
      this.emitStatusChanged(status, this._error);
    }
  }

  protected abstract doConnect(signal?: AbortSignal): Promise<T>;
  protected abstract doDisconnect(conn: T): void;

  private innerConnect() {
    if (this.status !== "connecting") {
      this.reconnectingAbort = undefined;
      this.setStatus("connecting");
      const basePhase: TransportConnectionPhase =
        this.hasConnectedOnce || this.retryAttempt > 0
          ? "reconnecting"
          : "connecting";
      const phase: TransportConnectionPhase = isBrowserOffline()
        ? "offline"
        : basePhase;
      this.emitTransportState({
        phase,
        retryAttempt: this.retryAttempt,
        errorMessage:
          basePhase === "reconnecting"
            ? sanitizeTransportError(this._error)
            : null,
      });
      const connectingAbort = new AbortController();
      this.connectingAbort = connectingAbort;
      const signal = connectingAbort.signal;
      const timeout = setTimeout(() => {
        if (!signal.aborted) {
          this.handleError(new Error("connecting timeout"));
        }
      }, this.connectingTimeout);
      this.doConnect(signal)
        .then((value) => {
          clearTimeout(timeout);
          if (!signal.aborted) {
            this._inner = value;
            this.hasConnectedOnce = true;
            this.permanentlyHalted = false;
            this.retryAttempt = 0;
            this.setStatus("connected");
            this.emitTransportState(CONNECTED_TRANSPORT_STATE);
          } else {
            try {
              this.doDisconnect(value);
            } catch (error) {
              logger.error(
                "Failed to disconnect",
                error instanceof Error
                  ? error.message
                  : "Unknown connection error",
              );
            }
          }
        })
        .catch((error) => {
          if (!signal.aborted) {
            clearTimeout(timeout);
            this.handleError(error as any);
          }
        });
    }
  }

  private innerDisconnect() {
    this.connectingAbort?.abort(MANUALLY_STOP);
    this.reconnectingAbort?.abort(MANUALLY_STOP);
    try {
      if (this._inner) {
        this.doDisconnect(this._inner);
      }
    } catch (error) {
      logger.error(
        "Failed to disconnect",
        error instanceof Error ? error.message : "Unknown connection error",
      );
    }
    this.reconnectingAbort = undefined;
    this.connectingAbort = undefined;
    this._inner = undefined;
  }

  /** Returns the delay before the next reconnection attempt.
   * Subclasses may override for exponential backoff or custom strategies. */
  protected nextRetryDelay(): number {
    return this.retryDelay;
  }

  /** Whether the given error is transient and the connection should retry.
   * Subclasses may override to classify certain errors as permanent (e.g.
   * authentication failures) so the reconnection loop stops immediately. */
  protected isRetriableError(_error?: Error): boolean {
    return true;
  }

  /** Classify a non-retriable error into `"auth_required"` vs generic `"error"`. */
  protected classifyNonRetriableError(
    _error?: Error,
  ): "auth_required" | "error" {
    return "error";
  }

  private handleError(reason?: Error) {
    if (this.permanentlyHalted && this.isRetriableError(reason)) {
      return;
    }
    this.innerDisconnect();
    // if the connection is closed, do not reconnect
    if (this.status === "closed") {
      this.retryAttempt = 0;
      return;
    }

    // permanent errors: stop retrying, stay in error state
    if (!this.isRetriableError(reason)) {
      this.permanentlyHalted = true;
      const phase = this.classifyNonRetriableError(reason);
      logger.error("Connection will not reconnect", reason?.message);
      this.setStatus("error", reason);
      this.emitTransportState({
        phase,
        retryAttempt: this.retryAttempt,
        errorMessage: sanitizeTransportError(reason),
      });
      return;
    }

    // Offline/reconnecting state remains observable. Expected retry attempts
    // use the same debug logger as the other storage paths.
    this.permanentlyHalted = false;
    logger.debug("Connection will reconnect", reason?.message);
    this.setStatus("error", reason);

    const delay = this.nextRetryDelay();
    this.retryAttempt++;
    const sanitizedError = sanitizeTransportError(reason);
    this.emitTransportState({
      phase: isBrowserOffline() ? "offline" : "reconnecting",
      retryAttempt: this.retryAttempt,
      errorMessage: sanitizedError,
    });

    this.reconnectingAbort = new AbortController();
    const signal = this.reconnectingAbort.signal;
    const timeout = setTimeout(() => {
      this.reconnectingAbort = undefined;
      if (signal.aborted) {
        return;
      }
      if (!reserveAutomaticRetry("connection")) {
        this.emitTransportState({
          phase: isBrowserOffline() ? "offline" : "error",
          retryAttempt: this.retryAttempt,
          errorMessage: sanitizedError,
        });
        return;
      }
      this.innerConnect();
    }, delay);
    signal.addEventListener("abort", () => {
      clearTimeout(timeout);
    });
  }

  connect() {
    this.refCount++;
    if (this.refCount === 1) {
      this.attachOnlineListeners();
      this.innerConnect();
    }
  }

  /**
   * Immediately attempt reconnection while active consumers hold a reference,
   * bypassing any pending backoff sleep or previously halted error/auth state.
   */
  reconnect() {
    if (
      this.refCount === 0 ||
      this.status === "closed" ||
      this.status === "connected"
    ) {
      return;
    }
    this.reconnectingAbort?.abort(MANUALLY_STOP);
    this.reconnectingAbort = undefined;
    this.permanentlyHalted = false;
    if (this.status === "connecting") {
      return;
    }
    if (this.hasConnectedOnce && this.retryAttempt === 0) {
      this.retryAttempt = 1;
    }
    this.innerConnect();
  }

  disconnect(force?: boolean) {
    if (force) {
      this.refCount = 0;
    } else {
      this.refCount = Math.max(this.refCount - 1, 0);
    }
    if (this.refCount === 0) {
      this.detachOnlineListeners();
      this.innerDisconnect();
      this.hasConnectedOnce = false;
      this.retryAttempt = 0;
      this.permanentlyHalted = false;
      this._error = undefined;
      this.setStatus("closed");
    }
  }

  waitForConnected(signal?: AbortSignal) {
    return new Promise<void>((resolve, reject) => {
      if (this.status === "connected") {
        resolve();
        return;
      }

      const onAbort = () => {
        reject(signal?.reason);
        off();
      };
      const off = this.onStatusChanged((status) => {
        if (status === "connected") {
          signal?.removeEventListener("abort", onAbort);
          resolve();
          off();
        }
      });

      if (signal?.aborted) {
        onAbort();
      } else {
        signal?.addEventListener("abort", onAbort, { once: true });
      }
    });
  }

  onStatusChanged(
    cb: (status: ConnectionStatus, error?: Error) => void,
  ): () => void {
    const subscription = subscribeSynchronousEvents(
      this.statusChanges,
      ([status, error]) => cb(status, error),
    );
    return () => subscription.unsubscribe();
  }

  onTransportStateChanged(
    cb: (state: TransportConnectionState) => void,
  ): () => void {
    const subscription = subscribeSynchronousEvents(
      this.transportStateChanges,
      (state) => cb(state),
    );
    return () => subscription.unsubscribe();
  }

  private readonly emitStatusChanged = (
    status: ConnectionStatus,
    error?: Error,
  ) => {
    this.statusChanges.next([status, error]);
  };
}

export class DummyConnection implements Connection<undefined> {
  readonly status: ConnectionStatus = "connected";
  readonly inner: undefined;
  readonly transportState: TransportConnectionState = CONNECTED_TRANSPORT_STATE;

  connect(): void {
    return;
  }
  disconnect(): void {
    return;
  }
  reconnect(): void {
    return;
  }
  waitForConnected(_signal?: AbortSignal): Promise<void> {
    return Promise.resolve();
  }
  onStatusChanged(
    _cb: (status: ConnectionStatus, error?: Error) => void,
  ): () => void {
    return () => {};
  }
  onTransportStateChanged(
    _cb: (state: TransportConnectionState) => void,
  ): () => void {
    return () => {};
  }
}
