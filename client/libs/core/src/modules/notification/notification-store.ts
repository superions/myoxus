// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  getDocDefaultRoleQuery,
  listNotificationsQuery,
  type ListNotificationsQuery,
  mentionUserMutation,
  type MentionUserMutationVariables,
  notificationCountQuery,
  type NotificationListFilterInput,
  type PaginationInput,
  readAllNotificationsMutation,
  readNotificationMutation,
} from "@myoxus/graphql";
import { Store } from "@myoxus/infra";
import { map, type Observable, of, switchMap } from "rxjs";

import type { AuthService, GraphQLService, ServerService } from "../server";
import type { GlobalSessionState } from "../storage";

export { NotificationType } from "@myoxus/graphql";

type UserNotificationsConnection = NonNullable<
  ListNotificationsQuery["currentUser"]
>["notifications"];

export type Notification = UserNotificationsConnection["edges"][number]["node"];
export type NotificationBody = Notification["body"];
export type NotificationFilter = NotificationListFilterInput;

export type MentionDocumentPayload =
  MentionUserMutationVariables["input"]["doc"];

function formatActorCounterKey(serverId: string, accountId: string): string {
  return `notification-count:${serverId}:${accountId}`;
}

function coerceNonNegativeCount(raw: unknown): number {
  return typeof raw === "number" ? raw : 0;
}

/**
 * Persistence adapter for notification GraphQL operations and actor-scoped
 * unread counter storage.
 */
export class NotificationStore extends Store {
  private readonly gqlClient: GraphQLService;
  private readonly serverInfo: ServerService;
  private readonly sessionStorage: GlobalSessionState;
  private readonly authSession: AuthService;

  constructor(
    graphql: GraphQLService,
    server: ServerService,
    sessionCache: GlobalSessionState,
    auth: AuthService,
  ) {
    super();
    this.gqlClient = graphql;
    this.serverInfo = server;
    this.sessionStorage = sessionCache;
    this.authSession = auth;
  }

  watchNotificationCountCache(): Observable<number> {
    const serverId = this.serverInfo.server.id;
    return this.authSession.session.account$.asObservable().pipe(
      switchMap((account) => {
        if (!account) {
          return of(0);
        }
        return this.sessionStorage.watch<number>(
          formatActorCounterKey(serverId, account.id),
        );
      }),
      map(coerceNonNegativeCount),
    );
  }

  setNotificationCountCache(nextTotal: number): void {
    const currentUser = this.authSession.session.account$.value;
    if (!currentUser) {
      return;
    }
    const key = formatActorCounterKey(
      this.serverInfo.server.id,
      currentUser.id,
    );
    this.sessionStorage.set(key, nextTotal);
  }

  async mentionUser(
    recipientId: string,
    workspaceId: string,
    targetDoc: MentionDocumentPayload,
  ): Promise<string> {
    const payload = await this.gqlClient.gql({
      query: mentionUserMutation,
      variables: {
        input: {
          doc: targetDoc,
          userId: recipientId,
          workspaceId,
        },
      },
    });
    return payload.mentionUser;
  }

  async documentTargetExists(
    workspaceId: string,
    docId: string,
  ): Promise<boolean> {
    const payload = await this.gqlClient.gql({
      query: getDocDefaultRoleQuery,
      variables: { docId, workspaceId },
    });
    return payload.workspace?.doc != null;
  }

  async readAllNotifications(): Promise<void> {
    await this.gqlClient.gql({ query: readAllNotificationsMutation });
  }

  async readNotification(notificationId: string): Promise<void> {
    await this.gqlClient.gql({
      query: readNotificationMutation,
      variables: { id: notificationId },
    });
  }

  async listNotification(
    pagination: PaginationInput,
    filter: NotificationFilter,
    abortSignal?: AbortSignal,
  ) {
    const payload = await this.gqlClient.gql({
      context: { signal: abortSignal },
      query: listNotificationsQuery,
      variables: { filter, pagination },
    });
    return payload.currentUser?.notifications;
  }

  async getNotificationCount(abortSignal?: AbortSignal) {
    const payload = await this.gqlClient.gql({
      context: { signal: abortSignal },
      query: notificationCountQuery,
    });
    return payload.currentUser?.notifications.totalCount;
  }
}
