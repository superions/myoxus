// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { OnEvent, Service } from "@myoxus/infra";
import { onNotificationChanged } from "@myoxus/storage/cloud";

import type { AuthService } from "../server";
import { AccountChanged } from "../server/events/account-changed";
import { ActorFence } from "./actor-fence";
import {
  NotificationFeed,
  type NotificationFeedSnapshot,
} from "./entities/feed";
import type {
  MentionDocumentPayload,
  NotificationFilter,
  NotificationStore,
} from "./notification-store";
import type { NotificationCountService } from "./unread-count-service";

interface OptimisticReadSpec {
  applyOptimistic: (feeds: Iterable<NotificationFeed>) => boolean;
  computeNextBadge: (currentBadge: number) => number;
  commitRemote: () => Promise<void>;
}

/**
 * Coordinates live notification feeds, deduplicates concurrent single-read
 * mutations, and runs actor-fenced optimistic read transactions.
 */
@OnEvent(AccountChanged, (svc) => svc.onAccountSwitched)
export class NotificationService extends Service {
  private readonly feedRegistry = new Set<NotificationFeed>();
  private readonly inflightReads = new Map<string, Promise<void>>();
  private readonly fence: ActorFence;
  private readonly detachPushListener: () => void;

  constructor(
    private readonly repository: NotificationStore,
    private readonly badgeCounter: NotificationCountService,
    auth: AuthService,
  ) {
    super();
    this.fence = new ActorFence(auth);
    this.detachPushListener = onNotificationChanged(() => {
      if (this.fence.isClosed) return;
      for (const feed of this.feedRegistry) {
        void feed.refresh();
      }
    });
  }

  private async runOptimisticReadTransaction(
    spec: OptimisticReadSpec,
  ): Promise<void> {
    const actor = this.fence.capture();
    if (!this.fence.isAuthenticated(actor)) {
      return;
    }

    const snapshots = Array.from(
      this.feedRegistry,
      (feed): readonly [NotificationFeed, NotificationFeedSnapshot] => [
        feed,
        feed.snapshot(),
      ],
    );
    const priorBadge = this.badgeCounter.count$.value;
    const badgeUpdated = spec.applyOptimistic(this.feedRegistry);
    if (badgeUpdated) {
      this.badgeCounter.setCount(spec.computeNextBadge(priorBadge));
    }
    const committedRevision = this.badgeCounter.revision;

    try {
      await spec.commitRemote();
    } catch (failure: unknown) {
      if (!this.fence.isAuthenticated(actor)) {
        return;
      }
      for (const [feed, snapshot] of snapshots) {
        feed.restore(snapshot);
      }
      if (badgeUpdated && this.badgeCounter.revision === committedRevision) {
        this.badgeCounter.setCount(priorBadge);
      }
      throw failure;
    }
  }

  createFeed(filter: NotificationFilter): NotificationFeed {
    const instance = new NotificationFeed(
      this.repository,
      {
        canRead: () => this.fence.canServeCurrentAccount(),
        readAllNotifications: () => this.readAllNotifications(),
        readNotification: (notificationId) =>
          this.readNotification(notificationId),
        release: (target) => {
          this.feedRegistry.delete(target);
        },
        setGlobalUnreadCount: (nextCount) => {
          if (this.fence.canServeCurrentAccount()) {
            this.badgeCounter.setCount(nextCount);
          }
        },
      },
      filter,
    );
    this.feedRegistry.add(instance);
    return instance;
  }

  onAccountSwitched(): void {
    const nextAccountId = this.fence.rotate();
    this.inflightReads.clear();

    for (const feed of this.feedRegistry) {
      feed.reset();
    }
    if (nextAccountId !== null) {
      for (const feed of this.feedRegistry) {
        void feed.refresh();
      }
    }
  }

  readNotification(notificationId: string): Promise<void> {
    if (!this.fence.isAuthenticated(this.fence.capture())) {
      return Promise.resolve();
    }

    const existing = this.inflightReads.get(notificationId);
    if (existing) {
      return existing;
    }

    const pending = this.runOptimisticReadTransaction({
      applyOptimistic: (feeds) => {
        let changed = false;
        for (const feed of feeds) {
          if (feed.applyRead(notificationId)) {
            changed = true;
          }
        }
        return changed;
      },
      commitRemote: () => this.repository.readNotification(notificationId),
      computeNextBadge: (current) => Math.max(0, current - 1),
    }).finally(() => {
      if (this.inflightReads.get(notificationId) === pending) {
        this.inflightReads.delete(notificationId);
      }
    });

    this.inflightReads.set(notificationId, pending);
    return pending;
  }

  readAllNotifications(): Promise<void> {
    return this.runOptimisticReadTransaction({
      applyOptimistic: (feeds) => {
        for (const feed of feeds) {
          feed.applyReadAll();
        }
        return true;
      },
      commitRemote: () => this.repository.readAllNotifications(),
      computeNextBadge: () => 0,
    });
  }

  documentTargetExists(workspaceId: string, docId: string): Promise<boolean> {
    return this.repository.documentTargetExists(workspaceId, docId);
  }

  mentionUser(
    recipientId: string,
    workspaceId: string,
    doc: MentionDocumentPayload,
  ): Promise<string> {
    return this.repository.mentionUser(recipientId, workspaceId, doc);
  }

  override dispose(): void {
    this.fence.close();
    this.inflightReads.clear();
    this.detachPushListener();
    const snapshot = Array.from(this.feedRegistry);
    this.feedRegistry.clear();
    for (const feed of snapshot) {
      feed.dispose();
    }
    super.dispose();
  }
}
