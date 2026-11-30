// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAIChatConfig } from "@myoxus/core/components/hooks/myoxus/use-ai-chat-config";
import { useEnableAI } from "@myoxus/core/components/hooks/myoxus/use-enable-ai";
import { readStoredMessages } from "@myoxus/core/editor/ai/blocks/ai-chat-block/ai-chat-block";
import { StoredChatMessages } from "@myoxus/core/editor/ai/blocks/ai-chat-block/components/stored-chat-messages";
import type { AIChatBlockModel } from "@myoxus/core/editor/ai/blocks/ai-chat-block/model/ai-chat-model";
import {
  ChatBlockPeek,
  type ChatBlockPeekProps,
} from "@myoxus/core/editor/ai/conversation/chat-block-peek";
import type { CopilotGeneratedFile } from "@myoxus/core/editor/ai/conversation/types";
import { downloadSavedCopilotFile } from "@myoxus/core/editor/ai/engine/transport";
import { AIToolsConfigService } from "@myoxus/core/modules/ai-button";
import { AIModelService } from "@myoxus/core/modules/ai-button/services/models";
import { FetchService } from "@myoxus/core/modules/server";
import { useService, useServiceOptional } from "@myoxus/infra";
import { Box, Scrollable } from "@myoxus/ui-facade";
import type { EditorHost } from "@virgultum/editor/std";
import { useCallback, useMemo, useSyncExternalStore } from "react";

import { PeekViewService } from "../service";

export interface AIChatBlockPeekViewProps {
  readonly model: AIChatBlockModel;
  readonly host: EditorHost;
}

const noopSubscribe = () => () => {};

/**
 * Renders persisted AI chat messages in read-only mode when workspace AI is
 * disabled or the underlying document cannot be edited.
 */
export function ReadonlyAIChatBlockPeekView({
  model,
  host,
}: AIChatBlockPeekViewProps) {
  const fetcher = useServiceOptional(FetchService);
  const peekService = useServiceOptional(PeekViewService);
  const chatConfig = useAIChatConfig();

  const rawMessages = useSyncExternalStore(
    (notify) => {
      const stream = model.props.messages$;
      if (!stream?.subscribe) return noopSubscribe();
      return stream.subscribe(notify);
    },
    () => model.props.messages$?.value ?? model.props.messages,
  );

  const storedMessages = useMemo(
    () => readStoredMessages(rawMessages),
    [rawMessages],
  );

  const handleDownloadArtifact = useCallback(
    async (artifact: CopilotGeneratedFile, isActive: () => boolean) => {
      if (!fetcher) return;
      await downloadSavedCopilotFile(fetcher.fetch, artifact, isActive);
    },
    [fetcher],
  );

  return (
    <Scrollable.Root flex="1 1 0" h="100%" minHeight={0}>
      <Scrollable.Viewport fill scrollbars="y">
        <Box p="xl">
          <StoredChatMessages
            host={host}
            messages={storedMessages}
            peekViewService={peekService}
            docDisplayConfig={chatConfig.docDisplayConfig}
            showGeneratedFiles
            readOnly
            downloadSavedFile={fetcher ? handleDownloadArtifact : undefined}
          />
        </Box>
      </Scrollable.Viewport>
      <Scrollable.Scrollbar />
    </Scrollable.Root>
  );
}

function InteractiveChatPeekHost({ model, host }: AIChatBlockPeekViewProps) {
  const chatConfig = useAIChatConfig();
  const toolsConfig = useService(AIToolsConfigService);
  const models = useService(AIModelService);
  const peekService = useService(PeekViewService);

  const peekProps: ChatBlockPeekProps = {
    ...chatConfig,
    blockModel: model,
    host,
    aiToolsConfigService: toolsConfig,
    aiModelService: models,
    peekViewService: peekService,
  };

  return (
    <Box h="100%">
      <ChatBlockPeek {...peekProps} />
    </Box>
  );
}

/**
 * Hosts either the interactive AI chat continuation peek or its read-only
 * persisted transcript fallback depending on workspace permissions and flags.
 */
export function AIChatBlockPeekView({ model, host }: AIChatBlockPeekViewProps) {
  const workspaceAiActive = useEnableAI();
  const toolsService = useServiceOptional(AIToolsConfigService);
  const modelService = useServiceOptional(AIModelService);
  const store = host.store;
  const readonly = useSyncExternalStore(
    (notify) => {
      const stream = store.readonly$;
      if (!stream?.subscribe) return noopSubscribe();
      return stream.subscribe(notify);
    },
    () => store.readonly,
  );

  const canContinue =
    workspaceAiActive &&
    !readonly &&
    Boolean(toolsService) &&
    Boolean(modelService);

  if (!canContinue) {
    return <ReadonlyAIChatBlockPeekView model={model} host={host} />;
  }

  return <InteractiveChatPeekHost model={model} host={host} />;
}
