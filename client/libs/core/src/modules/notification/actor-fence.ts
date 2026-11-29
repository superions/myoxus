// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { AuthService } from "../server";

export interface ActorStamp {
  readonly accountId: string | null;
  readonly epoch: number;
}

/**
 * Tracks the active authenticated account across async boundaries so stale
 * responses or failed mutations from a previous actor or disposed service are
 * silently discarded.
 */
export class ActorFence {
  private epoch = 0;
  private closed = false;
  private boundAccountId: string | null;

  constructor(private readonly auth: AuthService) {
    this.boundAccountId = this.readLiveAccountId();
  }

  private readLiveAccountId(): string | null {
    return this.auth.session.account$.value?.id ?? null;
  }

  get isClosed(): boolean {
    return this.closed;
  }

  get accountId(): string | null {
    return this.boundAccountId;
  }

  capture(): ActorStamp {
    return {
      accountId: this.boundAccountId,
      epoch: this.epoch,
    };
  }

  captureLive(): ActorStamp {
    return {
      accountId: this.readLiveAccountId(),
      epoch: this.epoch,
    };
  }

  isActive(stamp: ActorStamp): boolean {
    return (
      !this.closed &&
      stamp.epoch === this.epoch &&
      stamp.accountId === this.readLiveAccountId()
    );
  }

  isAuthenticated(stamp: ActorStamp): boolean {
    return (
      this.isActive(stamp) &&
      stamp.accountId !== null &&
      stamp.accountId === this.boundAccountId
    );
  }

  canServeCurrentAccount(): boolean {
    return (
      !this.closed &&
      this.boundAccountId !== null &&
      this.readLiveAccountId() === this.boundAccountId
    );
  }

  rotate(): string | null {
    this.epoch += 1;
    this.boundAccountId = this.readLiveAccountId();
    return this.boundAccountId;
  }

  close(): void {
    this.closed = true;
    this.epoch += 1;
  }
}
