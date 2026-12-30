// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { NotificationServiceImpl } from "@myoxus/core/editor/view-extensions/editor-view/notification-service";
import type { AIToolsConfigService } from "@myoxus/core/modules/ai-button";
import type { AIModelService } from "@myoxus/core/modules/ai-button/services/models";
import { useSignalValue } from "@myoxus/core/modules/doc-info/utils";
import type { PeekViewService } from "@myoxus/core/modules/peek-view";
import { useI18n } from "@myoxus/i18n";
import { SaveIcon } from "@myoxus/icons/react";
import { Button, Group, useConfirmModal } from "@myoxus/ui-facade";
import type { EditorHost } from "@virgultum/editor/std";
import { useCallback, useEffect, useMemo, useRef } from "react";

import type { AIChatBlockModel } from "../blocks/ai-chat-block/model/ai-chat-model";
import { AssistantReply } from "../chat-panel/message/assistant";
import {
  ChatPeekConversation,
  ChatUserMessage,
} from "../components/message-chrome";
import {
  AIProvider,
  ChatBlockPeekViewActions,
  constructUserInfoWithMessages,
  queryHistoryMessages,
} from "../engine";
import { ConversationComposer } from "./composer";
import { ConversationSessionStore } from "./conversation-store";
import {
  type AIReasoningConfig,
  ChatMessagesSchema,
  type DocDisplayConfig,
  type HistoryMessage,
  type SearchMenuConfig,
  StreamObjectSchema,
} from "./types";

export interface ChatBlockPeekProps {
  blockModel: AIChatBlockModel;
  host: EditorHost;
  docDisplayConfig: DocDisplayConfig;
  searchMenuConfig: SearchMenuConfig;
  reasoningConfig: AIReasoningConfig;
  aiToolsConfigService: AIToolsConfigService;
  aiModelService: AIModelService;
  peekViewService: PeekViewService;
}

function parseBlockMessages(raw: string): HistoryMessage[] {
  if (!raw) return [];
  try {
    const parsed = ChatMessagesSchema.safeParse(JSON.parse(raw));
    return parsed.success ? parsed.data : [];
  } catch {
    return [];
  }
}

/**
 * AI Chat Block Peek host reusing `ConversationSessionStore`, `AssistantReply`,
 * and `ConversationComposer` while preserving fork-on-write block persistence.
 */
export function ChatBlockPeek({
  blockModel,
  host,
  docDisplayConfig,
  searchMenuConfig,
  reasoningConfig,
  aiToolsConfigService,
  aiModelService,
  peekViewService,
}: ChatBlockPeekProps) {
  const t = useI18n();
  const confirmModal = useConfirmModal();
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const forkSessionIdRef = useRef<string | null>(null);

  const notificationService = useMemo(
    () =>
      new NotificationServiceImpl(
        confirmModal.closeConfirmModal,
        confirmModal.openConfirmModal,
      ),
    [confirmModal.closeConfirmModal, confirmModal.openConfirmModal],
  );

  const workspaceId = host.store.workspace.id;
  const docId = host.store.id;
  const beforeSendRef = useRef<() => Promise<void>>(async () => {});

  const store = useMemo(
    () =>
      new ConversationSessionStore({
        workspaceId,
        docId,
        independentMode: false,
        docDisplayConfig,
        aiToolsConfigService,
        aiModelService,
        notificationService,
        getHost: () => host,
        isReasoningEnabled: () => Boolean(reasoningConfig.enabled.value),
        getReasoningLevel: () => reasoningConfig.level?.value,
        beforeSend: () => beforeSendRef.current(),
      }),
    [
      aiModelService,
      aiToolsConfigService,
      docDisplayConfig,
      docId,
      host,
      notificationService,
      reasoningConfig,
      workspaceId,
    ],
  );

  // Hydrate persisted block messages and enrich with remote stream artifacts.
  useEffect(() => {
    store.activate();
    void aiModelService.reloadSilent?.();
    let alive = true;
    const base = parseBlockMessages(blockModel.props.messages);
    store.messages$.value = base;
    void Promise.resolve(AIProvider.userInfo).then((userInfo) => {
      if (alive && userInfo) {
        store.messages$.value = constructUserInfoWithMessages(
          store.messages$.value,
          userInfo,
        );
      }
    });

    const { rootWorkspaceId, sessionId } = blockModel.props;
    if (rootWorkspaceId && sessionId) {
      void queryHistoryMessages(rootWorkspaceId, sessionId)
        .then((remote) => {
          if (!alive || !remote.length) return;
          store.messages$.value = store.messages$.value.map((msg, idx) => {
            const parsed = StreamObjectSchema.array().safeParse(
              remote[idx]?.streamObjects,
            );
            return {
              ...msg,
              streamObjects: parsed.success ? parsed.data : msg.streamObjects,
              attachments: remote[idx]?.attachments ?? msg.attachments,
              generatedFiles: remote[idx]?.generatedFiles ?? msg.generatedFiles,
            };
          });
        })
        .catch(() => {});
    }

    return () => {
      alive = false;
      store.dispose();
    };
  }, [aiModelService, blockModel, store]);

  const messages = useSignalValue(store.messages$);
  const status = useSignalValue(store.status$);
  const error = useSignalValue(store.error$);
  const session = useSignalValue(store.session$);

  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    if (status === "transmitting" || status === "loading") {
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
    }
  }, [messages.length, status]);

  const ensureForkedSession = useCallback(async () => {
    if (forkSessionIdRef.current) return forkSessionIdRef.current;
    const { rootWorkspaceId, rootDocId, sessionId } = blockModel.props;
    if (!sessionId || !AIProvider.forkChat) return null;
    const currentMessages = store.messages$.value;
    const forked = await AIProvider.forkChat({
      workspaceId: rootWorkspaceId || workspaceId,
      docId: rootDocId || docId,
      sessionId,
      latestMessageId: currentMessages.at(-1)?.id,
    });
    if (forked) {
      forkSessionIdRef.current = forked;
      const loaded = await AIProvider.session?.getSession(workspaceId, forked);
      if (loaded) store.session$.value = loaded;
    }
    return forked;
  }, [blockModel.props, docId, store, workspaceId]);

  beforeSendRef.current = async () => {
    await ensureForkedSession();
  };

  const handleSaveToBlock = useCallback(() => {
    if (host.store.readonly) return;
    const serialized = JSON.stringify(store.messages$.value);
    host.store.updateBlock(blockModel, {
      messages: serialized,
      ...(forkSessionIdRef.current
        ? { sessionId: forkSessionIdRef.current }
        : {}),
    });
    notificationService.toast(t["com.myoxus.ai.chat-panel.block-saved"]());
  }, [blockModel, host.store, notificationService, store, t]);

  return (
    <ChatPeekConversation
      viewportRef={(el) => {
        viewportRef.current = el;
      }}
      header={
        <Group gap="xs">
          {!host.store.readonly ? (
            <Button
              size="compact-xs"
              prefix={<SaveIcon />}
              data-testid="chat-block-peek-save"
              onClick={handleSaveToBlock}
            >
              {t["com.myoxus.ai.chat-panel.save-as-block"]()}
            </Button>
          ) : null}
        </Group>
      }
      composer={
        <ConversationComposer
          store={store}
          docDisplayConfig={docDisplayConfig}
          searchMenuConfig={searchMenuConfig}
          reasoningConfig={reasoningConfig}
          aiToolsConfigService={aiToolsConfigService}
          aiModelService={aiModelService}
          disabled={host.store.readonly}
        />
      }
    >
      {messages.map((msg, idx) => {
        const isLast = idx === messages.length - 1;
        if (msg.role === "user") {
          return (
            <ChatUserMessage
              key={msg.id}
              avatarUrl={msg.avatarUrl}
              name={msg.userName}
              text={msg.content}
              images={msg.attachments}
            />
          );
        }
        return (
          <AssistantReply
            key={msg.id}
            item={msg}
            status={isLast ? status : "success"}
            error={isLast ? error : null}
            sessionId={session?.sessionId ?? blockModel.props.sessionId}
            host={host}
            actions={ChatBlockPeekViewActions}
            docDisplayConfig={docDisplayConfig}
            peekViewService={peekViewService}
            notificationService={notificationService}
            retry={isLast ? () => void store.retryLastTurn(msg.id) : undefined}
          />
        );
      })}
    </ChatPeekConversation>
  );
}
