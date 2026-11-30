// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  effect,
  exhaustMapWithTrailing,
  fromPromise,
  LiveData,
  OnEvent,
  Service,
  smartRetry,
} from "@myoxus/infra";
import { onNotificationChanged } from "@myoxus/storage/cloud";
import { catchError, EMPTY, finalize, mergeMap, switchMap, timer } from "rxjs";

import { ApplicationFocused } from "../lifecycle/service/lifecycle";
import type { AuthService } from "../server";
import { AccountChanged } from "../server/events/account-changed";
import { ServerStarted } from "../server/events/server-started";
import { ActorFence } from "./actor-fence";
import type { NotificationStore } from "./notification-store";

const UNREAD_POLL_CADENCE_MS = 30_000;

/**
 * Maintains the live unread notification badge counter for the signed-in actor,
 * protected by an `ActorFence` against cross-account race conditions.
 */
@OnEvent(ApplicationFocused, (svc) => svc.onFocusRestored)
@OnEvent(ServerStarted, (svc) => svc.onServerReady)
@OnEvent(AccountChanged, (svc) => svc.handleAccountChanged)
export class NotificationCountService extends Service {
  readonly count$: LiveData<number>;
  readonly isLoading$ = new LiveData(false);
  readonly error$ = new LiveData<unknown>(null);
  readonly loggedIn$: LiveData<boolean>;

  private readonly fence: ActorFence;
  private readonly detachPushSubscription: () => void;
  private mutationRevision = 0;

  constructor(
    private readonly repository: NotificationStore,
    auth: AuthService,
  ) {
    super();
    this.fence = new ActorFence(auth);
    this.count$ = LiveData.from(
      this.repository.watchNotificationCountCache(),
      0,
    );
    this.loggedIn$ = auth.session.status$.map(
      (state) => state === "authenticated",
    );
    this.detachPushSubscription = onNotificationChanged(() => {
      this.triggerRefreshIfOpen();
    });
  }

  get revision(): number {
    return this.mutationRevision;
  }

  setCount(nextValue: number): void {
    if (this.fence.isClosed) return;
    this.mutationRevision += 1;
    this.repository.setNotificationCountCache(nextValue);
  }

  private triggerRefreshIfOpen(): void {
    if (!this.fence.isClosed) {
      this.revalidate();
    }
  }

  readonly revalidate = effect(
    switchMap(() =>
      timer(0, UNREAD_POLL_CADENCE_MS).pipe(
        exhaustMapWithTrailing(() => {
          const stamp = this.fence.captureLive();
          const signedIn = stamp.accountId !== null && this.loggedIn$.value;
          if (!signedIn) {
            if (this.fence.isActive(stamp)) {
              this.isLoading$.setValue(false);
              this.error$.setValue(null);
            }
            return EMPTY;
          }

          if (this.fence.isActive(stamp)) {
            this.isLoading$.setValue(true);
            this.error$.setValue(null);
          }

          return fromPromise((signal) =>
            this.repository.getNotificationCount(signal),
          ).pipe(
            mergeMap((fetchedTotal) => {
              if (this.fence.isActive(stamp)) {
                const normalized =
                  typeof fetchedTotal === "number" ? fetchedTotal : 0;
                this.setCount(normalized);
                this.isLoading$.setValue(false);
              }
              return EMPTY;
            }),
            smartRetry(),
            catchError((failure) => {
              if (this.fence.isActive(stamp)) {
                this.error$.setValue(failure);
                this.isLoading$.setValue(false);
              }
              return EMPTY;
            }),
            finalize(() => {
              if (this.fence.isActive(stamp)) {
                this.isLoading$.setValue(false);
              }
            }),
          );
        }),
      ),
    ),
  );

  onFocusRestored(): void {
    this.triggerRefreshIfOpen();
  }

  onServerReady(): void {
    this.triggerRefreshIfOpen();
  }

  handleAccountChanged(): void {
    if (this.fence.isClosed) return;
    this.fence.rotate();
    this.isLoading$.setValue(false);
    this.error$.setValue(null);
    this.setCount(0);
    this.revalidate();
  }

  override dispose(): void {
    if (this.fence.isClosed) return;
    this.fence.close();
    this.detachPushSubscription();
    this.revalidate.unsubscribe();
    super.dispose();
  }
}
