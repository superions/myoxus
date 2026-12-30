// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAIChatConfig } from "@myoxus/core/components/hooks/myoxus/use-ai-chat-config";
import type { PageAiBridge } from "@myoxus/core/editor/virgultum/doc-editor/page-ai-bridge";
import { NotificationServiceImpl } from "@myoxus/core/editor/view-extensions/editor-view/notification-service";
import {
  AIDraftService,
  AIToolsConfigService,
} from "@myoxus/core/modules/ai-button";
import { AIModelService } from "@myoxus/core/modules/ai-button/services/models";
import { useSignalValue } from "@myoxus/core/modules/doc-info/utils";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { useFramework, useService } from "@myoxus/infra";
import {
  Alert,
  Button,
  Group,
  MyoxusLoader,
  MyoxusText,
  useConfirmModal,
} from "@myoxus/ui-facade";
import type { EditorHost } from "@virgultum/editor/std";
import { useEffect, useMemo, useRef } from "react";

import { ChatToolbar } from "../components/ai-chat-toolbar/toolbar";
import { AIProvider, type CopilotClient } from "../engine";
import { ConversationComposer } from "./composer";
import {
  consumeSessionIdFromSearch,
  ConversationSessionStore,
} from "./conversation-store";
import { ConversationFeed } from "./message-feed";

export interface ConversationHostBundle {
  store: ConversationSessionStore | null;
  notificationService: NotificationServiceImpl;
  peekViewService: PeekViewService;
  aiToolsConfigService: AIToolsConfigService;
  aiModelService: AIModelService;
  aiDraftService: AIDraftService;
  docDisplayConfig: ReturnType<typeof useAIChatConfig>["docDisplayConfig"];
  searchMenuConfig: ReturnType<typeof useAIChatConfig>["searchMenuConfig"];
  reasoningConfig: ReturnType<typeof useAIChatConfig>["reasoningConfig"];
}

/** Shared DI + signal-store lifecycle hook for sidebar and standalone `/chat` hosts. */
export function useConversationHostBundle({
  workspaceId,
  docId,
  independentMode,
  client,
  getHost,
}: {
  workspaceId: string;
  docId?: string;
  independentMode: boolean;
  client?: CopilotClient;
  getHost: () => EditorHost | null | undefined;
}): ConversationHostBundle {
  const framework = useFramework();
  const workbench = useService(WorkbenchService).workbench;
  const modals = useConfirmModal();
  const chatCfg = useAIChatConfig();
  const lastAccountIdRef = useRef<string | null | undefined>(undefined);

  const aiToolsConfigService = framework.get(AIToolsConfigService);
  const aiModelService = framework.get(AIModelService);
  const aiDraftService = framework.get(AIDraftService);
  const peekViewService = framework.get(PeekViewService);

  const notificationService = useMemo(
    () =>
      new NotificationServiceImpl(
        modals.closeConfirmModal,
        modals.openConfirmModal,
      ),
    [modals.closeConfirmModal, modals.openConfirmModal],
  );

  const store = useMemo(() => {
    if (!workspaceId) return null;
    return new ConversationSessionStore({
      workspaceId,
      docId,
      independentMode,
      client,
      docDisplayConfig: chatCfg.docDisplayConfig,
      aiToolsConfigService,
      aiModelService,
      notificationService,
      getHost,
      isReasoningEnabled: () => Boolean(chatCfg.reasoningConfig.enabled.value),
      getReasoningLevel: () => chatCfg.reasoningConfig.level?.value,
    });
  }, [
    aiModelService,
    aiToolsConfigService,
    chatCfg.docDisplayConfig,
    chatCfg.reasoningConfig,
    client,
    docId,
    getHost,
    independentMode,
    notificationService,
    workspaceId,
  ]);

  useEffect(() => {
    if (!store) return;
    store.activate();
    // Pick up hot-reloaded model capabilities without flashing loading state.
    void aiModelService.reloadSilent?.();
    let active = true;
    const { sessionId } = consumeSessionIdFromSearch(
      workbench.location$.value.search,
    );
    void store.hydrate(sessionId).then((consumed) => {
      if (!active || !consumed || !sessionId) return;
      const current = new URLSearchParams(workbench.location$.value.search).get(
        "sessionId",
      );
      if (current === sessionId) {
        workbench.activeView$.value.updateQueryString(
          { sessionId: undefined },
          { replace: true },
        );
      }
    });
    store.startEmbeddingMonitor();

    const userSub = AIProvider.slots.userInfo.subscribe((info) => {
      const nextId = info?.id ?? null;
      if (
        lastAccountIdRef.current !== undefined &&
        lastAccountIdRef.current !== nextId
      ) {
        store.startNewThread();
        void store.hydrate(null);
      }
      lastAccountIdRef.current = nextId;
    });

    return () => {
      active = false;
      userSub.unsubscribe();
      store.dispose();
    };
  }, [aiModelService, store, workbench]);

  return {
    store,
    notificationService,
    peekViewService,
    aiToolsConfigService,
    aiModelService,
    aiDraftService,
    docDisplayConfig: chatCfg.docDisplayConfig,
    searchMenuConfig: chatCfg.searchMenuConfig,
    reasoningConfig: chatCfg.reasoningConfig,
  };
}

/** Shared chat toolbar bound directly to `ConversationHostBundle`. */
export function ConversationHostToolbar({
  bundle,
  onExpand,
  onOpenDoc,
}: {
  bundle: ConversationHostBundle;
  onExpand?: () => void;
  onOpenDoc: (docId: string, sessionId?: string) => void;
}) {
  const i18n = useI18n();
  const store = bundle.store;
  const session = useSignalValue(store?.session$);
  const status = useSignalValue(store?.status$);
  if (!store) return null;

  return (
    <ChatToolbar
      session={session ?? null}
      workspaceId={store.workspaceId}
      docId={store.docId}
      status={status ?? "idle"}
      docDisplayConfig={bundle.docDisplayConfig}
      notificationService={bundle.notificationService}
      onNewSession={() => store.startNewThread()}
      onTogglePin={() => store.togglePin()}
      onExpand={onExpand}
      onOpenSession={(sid) => store.openSession(sid)}
      onOpenDoc={onOpenDoc}
      onSessionDelete={async (target) => {
        await store.deleteSession(target, i18n);
      }}
    />
  );
}

/** Shared feed + error banner + embedding status + composer surface used by both sidebar and `/chat`. */
export function ConversationHostSurface({
  bundle,
  host,
  pageBridge,
  independentMode,
  alertMargin,
  onOpenDoc,
}: {
  bundle: ConversationHostBundle;
  host: EditorHost | null | undefined;
  pageBridge?: PageAiBridge | null;
  independentMode: boolean;
  alertMargin: "xs" | "sm";
  onOpenDoc: (docId: string) => void;
}) {
  const i18n = useI18n();
  const store = bundle.store;
  const session = useSignalValue(store?.session$);
  const sessionError = useSignalValue(store?.sessionError$);
  const embeddingProgress = useSignalValue(store?.embeddingProgress$) ?? [0, 0];
  if (!store) return null;

  const [done, total] = embeddingProgress;
  const isEmbedding = total > 0 && done < total;

  return (
    <>
      {isEmbedding ? (
        <Group
          gap="xs"
          px={alertMargin}
          py="xs"
          align="center"
          data-testid="chat-embedding-progress"
        >
          <MyoxusLoader size="xs" />
          <MyoxusText typographySlot="caption" tone="secondary">
            {i18n["com.myoxus.ai.chat-panel.embedding-progress"]({
              done: String(done),
              total: String(total),
            })}
          </MyoxusText>
        </Group>
      ) : null}
      {sessionError ? (
        <Alert color="myoxusError" role="alert" m={alertMargin}>
          <Group justify="space-between" wrap="nowrap">
            <MyoxusText>
              {i18n["com.myoxus.ai.chat-panel.session-error"]()}
            </MyoxusText>
            <Button
              size="compact-xs"
              onClick={() => void store.hydrate(session?.sessionId)}
            >
              {i18n["Retry"]()}
            </Button>
          </Group>
        </Alert>
      ) : null}
      <ConversationFeed
        store={store}
        host={host}
        pageBridge={pageBridge}
        independentMode={independentMode}
        docDisplayConfig={bundle.docDisplayConfig}
        peekViewService={bundle.peekViewService}
        notificationService={bundle.notificationService}
        onOpenDoc={onOpenDoc}
        composer={
          <ConversationComposer
            store={store}
            independentMode={independentMode}
            docDisplayConfig={bundle.docDisplayConfig}
            searchMenuConfig={bundle.searchMenuConfig}
            reasoningConfig={bundle.reasoningConfig}
            aiToolsConfigService={bundle.aiToolsConfigService}
            aiModelService={bundle.aiModelService}
            aiDraftService={bundle.aiDraftService}
          />
        }
      />
    </>
  );
}
