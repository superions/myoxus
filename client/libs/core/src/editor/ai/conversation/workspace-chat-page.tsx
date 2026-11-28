// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAIChatConfig } from "@myoxus/core/components/hooks/myoxus/use-ai-chat-config";
import { useEnableAI } from "@myoxus/core/components/hooks/myoxus/use-enable-ai";
import {
  RouteLogic,
  useNavigateHelper,
} from "@myoxus/core/components/hooks/use-navigate-helper";
import { WorkbenchToolsHeaderMenuButton } from "@myoxus/core/components/workbench-tools-menu";
import { WorkbenchRouteStatus } from "@myoxus/core/desktop/pages/404";
import { getViewManager } from "@myoxus/core/editor/manager/view";
import { NotificationServiceImpl } from "@myoxus/core/editor/view-extensions/editor-view/notification-service";
import {
  AIDraftService,
  AIToolsConfigService,
} from "@myoxus/core/modules/ai-button";
import { AIModelService } from "@myoxus/core/modules/ai-button/services/models";
import { useSignalValue } from "@myoxus/core/modules/doc-info/utils";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import {
  EventSourceService,
  FetchService,
  GraphQLService,
} from "@myoxus/core/modules/server";
import {
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { AiIcon, ArrowLeftIcon } from "@myoxus/icons/react";
import { useFramework, useService } from "@myoxus/infra";
import {
  Alert,
  Button,
  DialogFooterActions,
  Group,
  IconButton,
  MyoxusText,
  MyoxusTitle,
  Stack,
  useConfirmModal,
  WorkbenchHeaderFrame,
} from "@myoxus/ui-facade";
import { BlockStdScope } from "@virgultum/editor/std";
import type { Workspace } from "@virgultum/editor/store";
import { type ReactNode, useCallback, useEffect, useMemo, useRef } from "react";

import { ChatToolbar } from "../components/ai-chat-toolbar/toolbar";
import { CopilotClient } from "../engine";
import { ConversationComposer } from "./composer";
import {
  consumeSessionIdFromSearch,
  ConversationSessionStore,
} from "./conversation-store";
import { ConversationFeed } from "./message-feed";

function buildWorkspaceEditorScope(workspace: Workspace): BlockStdScope | null {
  workspace.meta.initialize();
  const store = workspace.docs.values().next().value?.getStore();
  if (!store) return null;
  const std = new BlockStdScope({
    store,
    extensions: [...getViewManager().config.init().value.get("page")],
  });
  std.render();
  return std;
}

/**
 * Standalone `/workspace/:id/chat` route host backed by the unified
 * `ConversationSessionStore` signal engine.
 */
export function WorkspaceChatPage() {
  const t = useI18n();
  const framework = useFramework();
  const confirmModal = useConfirmModal();
  const workbench = useService(WorkbenchService).workbench;
  const workspace = useService(WorkspaceService).workspace;
  const workspaceId = workspace.id;
  const graphqlService = useService(GraphQLService);
  const fetchService = useService(FetchService);
  const eventSourceService = useService(EventSourceService);
  const { jumpToPageBlock } = useNavigateHelper();
  const { docDisplayConfig, searchMenuConfig, reasoningConfig } =
    useAIChatConfig();

  const initialQueryRef = useRef(
    new URLSearchParams(workbench.location$.value.search),
  );
  const returnDocId = initialQueryRef.current.get("fromDocId");

  const client = useMemo(
    () =>
      new CopilotClient(
        graphqlService.gql,
        eventSourceService.eventSource,
        fetchService.fetch,
      ),
    [eventSourceService, fetchService, graphqlService],
  );

  const hostScope = useMemo(
    () => buildWorkspaceEditorScope(workspace.docCollection),
    [workspace],
  );

  const notificationService = useMemo(
    () =>
      new NotificationServiceImpl(
        confirmModal.closeConfirmModal,
        confirmModal.openConfirmModal,
      ),
    [confirmModal.closeConfirmModal, confirmModal.openConfirmModal],
  );

  const aiToolsConfigService = framework.get(AIToolsConfigService);
  const aiModelService = framework.get(AIModelService);
  const aiDraftService = framework.get(AIDraftService);
  const peekViewService = framework.get(PeekViewService);

  const store = useMemo(
    () =>
      new ConversationSessionStore({
        workspaceId,
        independentMode: true,
        client,
        docDisplayConfig,
        aiToolsConfigService,
        aiModelService,
        notificationService,
        getHost: () => hostScope?.host,
        isReasoningEnabled: () => Boolean(reasoningConfig.enabled.value),
      }),
    [
      aiModelService,
      aiToolsConfigService,
      client,
      docDisplayConfig,
      hostScope,
      notificationService,
      reasoningConfig,
      workspaceId,
    ],
  );

  useEffect(() => {
    const { sessionId } = consumeSessionIdFromSearch(
      workbench.location$.value.search,
    );
    void store.hydrate(sessionId);
    store.startEmbeddingMonitor();
    return () => store.dispose();
  }, [store, workbench]);

  const session = useSignalValue(store.session$);
  const status = useSignalValue(store.status$);
  const sessionError = useSignalValue(store.sessionError$);

  const handleOpenDoc = useCallback(
    (docId: string, sessionId?: string) => {
      if (sessionId) {
        workbench.open(`/${docId}?sessionId=${encodeURIComponent(sessionId)}`);
      } else {
        jumpToPageBlock(workspaceId, docId);
      }
    },
    [jumpToPageBlock, workbench, workspaceId],
  );

  return (
    <>
      <ViewTitle title={t["com.myoxus.sidebar.tab.chat"]()} />
      <ViewIcon icon="ai" />
      <ViewHeader>
        <WorkbenchHeaderFrame
          left={
            returnDocId ? (
              <IconButton
                size="small"
                aria-label={t["Back"]()}
                tooltip={t["Back"]()}
                onClick={() => workbench.open(`/${returnDocId}`)}
              >
                <ArrowLeftIcon />
              </IconButton>
            ) : undefined
          }
          title={
            <MyoxusTitle order={4}>
              {t["com.myoxus.sidebar.tab.chat"]()}
            </MyoxusTitle>
          }
          right={
            <Group gap="xs" wrap="nowrap">
              <ChatToolbar
                session={session}
                workspaceId={workspaceId}
                status={status}
                docDisplayConfig={docDisplayConfig}
                notificationService={notificationService}
                onNewSession={() => store.startNewThread()}
                onTogglePin={() => store.togglePin()}
                onOpenSession={(sid) => store.openSession(sid)}
                onOpenDoc={(targetDocId, sid) =>
                  handleOpenDoc(targetDocId, sid)
                }
                onSessionDelete={async (target) => {
                  await store.deleteSession(target, t);
                }}
              />
              <WorkbenchToolsHeaderMenuButton />
            </Group>
          }
        />
      </ViewHeader>
      <ViewBody>
        <Stack h="100%" mih={0} gap={0} data-testid="workspace-chat-page">
          {sessionError ? (
            <Alert color="myoxusError" role="alert" m="sm">
              <Group justify="space-between" wrap="nowrap">
                <MyoxusText>
                  {t["com.myoxus.ai.chat-panel.session-error"]()}
                </MyoxusText>
                <Button
                  size="compact-xs"
                  onClick={() => void store.hydrate(session?.sessionId)}
                >
                  {t["Retry"]()}
                </Button>
              </Group>
            </Alert>
          ) : null}
          <ConversationFeed
            store={store}
            host={hostScope?.host}
            independentMode
            docDisplayConfig={docDisplayConfig}
            peekViewService={peekViewService}
            notificationService={notificationService}
            onOpenDoc={(id) => handleOpenDoc(id)}
            composer={
              <ConversationComposer
                store={store}
                independentMode
                docDisplayConfig={docDisplayConfig}
                searchMenuConfig={searchMenuConfig}
                reasoningConfig={reasoningConfig}
                aiToolsConfigService={aiToolsConfigService}
                aiModelService={aiModelService}
                aiDraftService={aiDraftService}
              />
            }
          />
        </Stack>
      </ViewBody>
    </>
  );
}

/** Route guard rendering an access-denied status when Copilot is disabled. */
export function WorkspaceChatAvailabilityGate({
  available,
  children,
}: {
  available: boolean;
  children: ReactNode;
}) {
  const t = useI18n();
  const { jumpToIndex } = useNavigateHelper();

  if (available) return children;

  return (
    <WorkbenchRouteStatus
      title={t["com.myoxus.workspace.chat.unavailable.title"]()}
      description={t["com.myoxus.workspace.chat.unavailable.description"]()}
      icon={<AiIcon />}
      viewIcon="ai"
      status="access-denied"
      actions={
        <DialogFooterActions>
          <Button onClick={() => jumpToIndex(RouteLogic.REPLACE)}>
            {t["com.myoxus.notFoundPage.backButton"]()}
          </Button>
        </DialogFooterActions>
      }
    />
  );
}

/** React Router lazy route entrypoint for `/chat`. */
export function Component() {
  const available = useEnableAI();
  const workspaceId = useService(WorkspaceService).workspace.id;
  return (
    <WorkspaceChatAvailabilityGate available={available}>
      <WorkspaceChatPage key={workspaceId} />
    </WorkspaceChatAvailabilityGate>
  );
}
