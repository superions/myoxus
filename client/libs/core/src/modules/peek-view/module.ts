// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Framework } from "@myoxus/infra";

import { WorkbenchService } from "../workbench";
import { WorkspaceScope, WorkspaceService } from "../workspace";
import { PeekViewEntity, PeekViewService } from "./service";

/** Registers the workspace-scoped peek-view service and entity. */
export function configurePeekViewModule(framework: Framework) {
  const scope = framework.scope(WorkspaceScope);
  scope.service(PeekViewService);
  scope.entity(PeekViewEntity, [WorkbenchService, WorkspaceService]);
}
