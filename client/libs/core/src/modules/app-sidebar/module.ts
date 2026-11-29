// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Framework } from "@myoxus/infra";

import { GlobalState } from "../storage";
import {
  AppSidebar,
  AppSidebarService,
  AppSidebarState,
  AppSidebarStateStorage,
} from "./sidebar-state";

/** Registers the navigation sidebar service, entity, and persisted state adapter. */
export function configureAppSidebarModule(framework: Framework) {
  framework
    .service(AppSidebarService)
    .entity(AppSidebar, [AppSidebarState])
    .impl(AppSidebarState, AppSidebarStateStorage, [GlobalState]);
}
