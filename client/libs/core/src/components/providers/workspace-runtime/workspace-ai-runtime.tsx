// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: MIT

import { setupAIProvider } from "@myoxus/core/editor/ai/engine/runtime";
import { CopilotClient } from "@myoxus/core/editor/ai/engine/transport";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import {
  AuthService,
  EventSourceService,
  FetchService,
  GraphQLService,
} from "@myoxus/core/modules/server";
import { TemplateDocService } from "@myoxus/core/modules/template-doc";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useService, useServiceOptional } from "@myoxus/infra";
import { useEffect } from "react";

const WorkspaceAIProviderRuntime = () => {
  const globalDialogService = useService(GlobalDialogService);
  const graphqlService = useService(GraphQLService);
  const fetchService = useService(FetchService);
  const eventSourceService = useService(EventSourceService);
  const authService = useService(AuthService);
  const workspaceService = useService(WorkspaceService);
  const templateDocService = useServiceOptional(TemplateDocService);

  useEffect(
    () =>
      setupAIProvider(
        new CopilotClient(
          graphqlService.gql,
          eventSourceService.eventSource,
          fetchService.fetch,
        ),
        globalDialogService,
        authService,
        workspaceService,
        templateDocService,
      ),
    [
      authService,
      eventSourceService,
      fetchService,
      globalDialogService,
      graphqlService,
      templateDocService,
      workspaceService,
    ],
  );

  return null;
};

export const WorkspaceAIRuntime = WorkspaceAIProviderRuntime;
