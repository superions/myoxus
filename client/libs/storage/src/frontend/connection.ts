// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  distinctUntilChanged,
  type Observable,
  ReplaySubject,
  share,
} from "rxjs";

import {
  sameTransportConnectionState,
  type TransportConnectionState,
} from "../connection";

export interface ConnectionSync {
  readonly state$: Observable<TransportConnectionState>;
  reconnect(): Promise<void>;
}

/**
 * Workspace-level transport connectivity frontend.
 *
 * Keeps Socket.IO / remote transport connection phases (`connected`,
 * `connecting`, `reconnecting`, `offline`, `auth_required`, `error`) separate
 * from Yjs CRDT document sync state (`DocFrontend`).
 */
export class ConnectionFrontend {
  readonly state$: Observable<TransportConnectionState>;

  constructor(private readonly sync: ConnectionSync) {
    this.state$ = this.sync.state$.pipe(
      distinctUntilChanged(sameTransportConnectionState),
      share({
        connector: () => new ReplaySubject<TransportConnectionState>(1),
      }),
    );
  }

  reconnect(): Promise<void> {
    return this.sync.reconnect();
  }
}
