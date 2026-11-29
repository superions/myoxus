// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Framework } from "@myoxus/infra";

import {
  AuthService,
  GraphQLService,
  ServerScope,
  ServerService,
} from "../server";
import { GlobalSessionState } from "../storage";
import { NotificationService } from "./notification-service";
import { NotificationStore } from "./notification-store";
import { NotificationCountService } from "./unread-count-service";

/** Registers the notification repository, unread counter, and feed coordinator on ServerScope. */
export function configureNotificationModule(framework: Framework): void {
  const scope = framework.scope(ServerScope);
  scope.store(NotificationStore, [
    GraphQLService,
    ServerService,
    GlobalSessionState,
    AuthService,
  ]);
  scope.service(NotificationCountService, [NotificationStore, AuthService]);
  scope.service(NotificationService, [
    NotificationStore,
    NotificationCountService,
    AuthService,
  ]);
}
