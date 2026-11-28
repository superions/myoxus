// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAIChatConfig } from "@myoxus/core/components/hooks/myoxus/use-ai-chat-config";
import type { MyoxusEditorContainer } from "@myoxus/core/editor/virgultum/doc-editor";
import { createPageAiBridge } from "@myoxus/core/editor/virgultum/doc-editor/page-ai-bridge";
import { NotificationServiceImpl } from "@myoxus/core/editor/view-extensions/editor-view/notification-service";
import {
  AIDraftService,
  AIToolsConfigService,
} from "@myoxus/core/modules/ai-button";
import { AIModelService } from "@myoxus/core/modules/ai-button/services/models";
import { useSignalValue } from "@myoxus/core/modules/doc-info/utils";
import { EditorService } from "@myoxus/core/modules/editor";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { ServerService } from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { useFramework, useService, useServiceOptional } from "@myoxus/infra";
import {
  Alert,
  Button,
  Group,
  MyoxusLoader,
  MyoxusText,
  Stack,
  useConfirmModal,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef } from "react";

import { ChatToolbar } from "../components/ai-chat-toolbar/toolbar";
import { AIProvider } from "../engine";
import { ConversationComposer } from "./composer";
import {
  consumeSessionIdFromSearch,
  ConversationSessionStore,
} from "./conversation-store";
import { ConversationFeed } from "./message-feed";

export interface SidebarChatHostProps {
  editor: MyoxusEditorContainer | null;
  onLoad?: ((component: HTMLElement) => void) | null;
}

/**
 * Right-sidebar document chat host backed by the unified
 * `ConversationSessionStore` signal engine.
 */
export function SidebarChatHost({ editor, onLoad }: SidebarChatHostProps) {
  const t = useI18n();
  const framework = useFramework();
  const workbench = useService(WorkbenchService).workbench;
  const owner = useServiceOptional(EditorService)?.editor;
  const confirmModal = useConfirmModal();
  const { docDisplayConfig, searchMenuConfig, reasoningConfig } =
    useAIChatConfig();

  const rootRef = useRef<HTMLDivElement | null>(null);
  const loadedRef = useRef(false);

  const doc = editor?.doc ?? owner?.doc.virgultumDoc;
  const host = editor?.host ?? null;
  const workspaceId = doc?.workspace.id ?? "";
  const docId = doc?.id;

  const aiToolsConfigService = framework.get(AIToolsConfigService);
  const aiModelService = framework.get(AIModelService);
  const aiDraftService = framework.get(AIDraftService);
  const peekViewService = framework.get(PeekViewService);
  const serverService = useServiceOptional(ServerService);

  const notificationService = useMemo(
    () =>
      new NotificationServiceImpl(
        confirmModal.closeConfirmModal,
        confirmModal.openConfirmModal,
      ),
    [confirmModal.closeConfirmModal, confirmModal.openConfirmModal],
  );

  const handleOpenDoc = useCallback(
    (targetDocId: string, targetSessionId?: string) => {
      const qs = targetSessionId
        ? `?sessionId=${encodeURIComponent(targetSessionId)}`
        : "";
      workbench.open(`/${targetDocId}${qs}`);
    },
    [workbench],
  );

  const pageBridge = useMemo(
    () =>
      doc
        ? createPageAiBridge({
            store: doc,
            getSelectedBlockIds: () => [],
            getActiveBlockId: () => null,
            notificationService,
            peekViewService,
            serverBaseUrl: serverService?.server.baseUrl ?? "",
            openDoc: (id) => handleOpenDoc(id),
          })
        : null,
    [doc, handleOpenDoc, notificationService, peekViewService, serverService],
  );

  const store = useMemo(() => {
    if (!workspaceId) return null;
    return new ConversationSessionStore({
      workspaceId,
      docId,
      independentMode: false,
      docDisplayConfig,
      aiToolsConfigService,
      aiModelService,
      notificationService,
      getHost: () => host,
      isReasoningEnabled: () => Boolean(reasoningConfig.enabled.value),
    });
  }, [
    aiModelService,
    aiToolsConfigService,
    docDisplayConfig,
    docId,
    host,
    notificationService,
    reasoningConfig,
    workspaceId,
  ]);

  useEffect(() => {
    if (!store) return;
    const { sessionId } = consumeSessionIdFromSearch(
      workbench.location$.value.search,
    );
    void store.hydrate(sessionId);
    store.startEmbeddingMonitor();
    return () => store.dispose();
  }, [store, workbench]);

  useEffect(() => {
    if (!loadedRef.current && rootRef.current && onLoad) {
      loadedRef.current = true;
      onLoad(rootRef.current);
    }
  }, [onLoad]);

  // Listen for editor-triggered open/send requests into this sidebar host.
  useEffect(() => {
    if (!store) return;
    const subOpen = AIProvider.slots.requestOpenWithChat.subscribe((params) => {
      if (!params) return;
      if (params.context?.quote || params.context?.markdown) {
        store.setSelectionContext(
          params.context.quote ?? "",
          params.context.markdown,
        );
      }
      if (params.context?.images?.length) {
        store.addImages(params.context.images);
      }
    });
    const subSend = AIProvider.slots.requestSendWithChat.subscribe((params) => {
      if (!params) return;
      if (params.context?.quote || params.context?.markdown) {
        store.setSelectionContext(
          params.context.quote ?? "",
          params.context.markdown,
        );
      }
      void store.sendPrompt(params.input);
    });
    return () => {
      subOpen.unsubscribe();
      subSend.unsubscribe();
    };
  }, [store]);

  const handleExpandToPage = useCallback(() => {
    const sid = store?.session$.value?.sessionId;
    const query = new URLSearchParams();
    if (sid) query.set("sessionId", sid);
    if (docId) query.set("fromDocId", docId);
    const suffix = query.toString() ? `?${query.toString()}` : "";
    workbench.open(`/chat${suffix}`);
  }, [docId, store, workbench]);

  if (!store) {
    return (
      <Stack align="center" justify="center" h="100%" p="md">
        <MyoxusLoader />
      </Stack>
    );
  }

  return (
    <SidebarChatBody
      rootRef={rootRef}
      store={store}
      host={host}
      pageBridge={pageBridge}
      docDisplayConfig={docDisplayConfig}
      searchMenuConfig={searchMenuConfig}
      reasoningConfig={reasoningConfig}
      aiToolsConfigService={aiToolsConfigService}
      aiModelService={aiModelService}
      aiDraftService={aiDraftService}
      peekViewService={peekViewService}
      notificationService={notificationService}
      onExpand={handleExpandToPage}
      onOpenDoc={handleOpenDoc}
      t={t}
    />
  );
}

function SidebarChatBody({
  rootRef,
  store,
  host,
  pageBridge,
  docDisplayConfig,
  searchMenuConfig,
  reasoningConfig,
  aiToolsConfigService,
  aiModelService,
  aiDraftService,
  peekViewService,
  notificationService,
  onExpand,
  onOpenDoc,
  t,
}: {
  rootRef: React.RefObject<HTMLDivElement | null>;
  store: ConversationSessionStore;
  host: ReturnType<typeof Object> | null;
  pageBridge: ReturnType<typeof createPageAiBridge> | null;
  docDisplayConfig: ReturnType<typeof useAIChatConfig>["docDisplayConfig"];
  searchMenuConfig: ReturnType<typeof useAIChatConfig>["searchMenuConfig"];
  reasoningConfig: ReturnType<typeof useAIChatConfig>["reasoningConfig"];
  aiToolsConfigService: AIToolsConfigService;
  aiModelService: AIModelService;
  aiDraftService: AIDraftService;
  peekViewService: PeekViewService;
  notificationService: NotificationServiceImpl;
  onExpand: () => void;
  onOpenDoc: (docId: string, sessionId?: string) => void;
  t: ReturnType<typeof useI18n>;
}) {
  const session = useSignalValue(store.session$);
  const status = useSignalValue(store.status$);
  const sessionError = useSignalValue(store.sessionError$);

  return (
    <Stack
      ref={rootRef}
      h="100%"
      mih={0}
      gap={0}
      data-myoxus-ui-role="sidebar-chat-host"
    >
      <Group justify="flex-end" p="xs">
        <ChatToolbar
          session={session}
          workspaceId={store.workspaceId}
          docId={store.docId}
          status={status}
          docDisplayConfig={docDisplayConfig}
          notificationService={notificationService}
          onNewSession={() => store.startNewThread()}
          onTogglePin={() => store.togglePin()}
          onExpand={onExpand}
          onOpenSession={(sid) => store.openSession(sid)}
          onOpenDoc={(targetDocId, sid) => onOpenDoc(targetDocId, sid)}
          onSessionDelete={async (target) => {
            await store.deleteSession(target, t);
          }}
        />
      </Group>
      {sessionError ? (
        <Alert color="myoxusError" role="alert" m="xs">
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
        host={host as never}
        pageBridge={pageBridge}
        independentMode={false}
        docDisplayConfig={docDisplayConfig}
        peekViewService={peekViewService}
        notificationService={notificationService}
        onOpenDoc={(id) => onOpenDoc(id)}
        composer={
          <ConversationComposer
            store={store}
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
  );
}

export { SidebarChatHost as EditorChatPanel };
