// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Framework } from "@myoxus/infra";

import { DocumentLifecycleStore } from "../doc/stores/document-lifecycle";
import { WorkspaceServerService } from "../server/services/workspace-server";
import { WorkspaceScope } from "../workspace/scopes/workspace";
import { WorkspaceService } from "../workspace/services/workspace";
import { DocumentCustomPropertiesService } from "./service";

export function configureDocumentCustomPropertiesModule(framework: Framework) {
  framework
    .scope(WorkspaceScope)
    .service(DocumentCustomPropertiesService, [
      WorkspaceService,
      WorkspaceServerService,
      DocumentLifecycleStore,
    ]);
}
