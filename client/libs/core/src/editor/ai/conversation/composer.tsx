// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  AIDraftService,
  AIToolsConfigService,
} from "@myoxus/core/modules/ai-button";
import type { AIModelService } from "@myoxus/core/modules/ai-button/services/models";
import { useSignalValue } from "@myoxus/core/modules/doc-info/utils";
import { useI18n } from "@myoxus/i18n";
import {
  AttachmentIcon,
  CollectionsIcon,
  FileIcon,
  TagIcon,
} from "@myoxus/icons/react";
import { Dropzone, Stack, useForm } from "@myoxus/ui-facade";
import {
  type ClipboardEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { AddContext } from "../components/ai-chat-chips/context-options";
import { DocumentContextChip } from "../components/ai-chat-chips/document-context-chip";
import {
  ChatChipsView,
  ChatChipView,
  ChatImagePreviewView,
} from "../components/ai-chat-chips/view";
import { ChatPreferenceMenu } from "../components/ai-chat-input/preference-menu";
import { ChatInputView } from "../components/ai-chat-input/view";
import type { ConversationSessionStore } from "./conversation-store";
import {
  type AIReasoningConfig,
  type ChatChip,
  type DocDisplayConfig,
  getChipIdentity,
  getChipTooltip,
  isAttachmentChip,
  isCollectionChip,
  isDocChip,
  isFileChip,
  isTagChip,
  type SearchMenuConfig,
} from "./types";

const COLLAPSED_CHIP_LIMIT = 4;

export interface ConversationComposerProps {
  store: ConversationSessionStore;
  docDisplayConfig: DocDisplayConfig;
  searchMenuConfig: SearchMenuConfig;
  reasoningConfig: AIReasoningConfig;
  aiToolsConfigService: AIToolsConfigService;
  aiModelService: AIModelService;
  aiDraftService?: AIDraftService;
  independentMode?: boolean;
  disabled?: boolean;
  onAfterSend?: () => void;
}

/**
 * Unified Copilot prompt composer powered by `@myoxus/ui-facade` `useForm`,
 * `Dropzone`, and `ConversationSessionStore` signals.
 */
export function ConversationComposer({
  store,
  docDisplayConfig,
  searchMenuConfig,
  reasoningConfig,
  aiToolsConfigService,
  aiModelService,
  aiDraftService,
  independentMode,
  disabled = false,
  onAfterSend,
}: ConversationComposerProps) {
  const t = useI18n();
  const status = useSignalValue(store.status$);
  const chips = useSignalValue(store.chips$);
  const images = useSignalValue(store.images$);
  const quote = useSignalValue(store.quote$);
  const retrievalAvailable = useSignalValue(store.retrievalAvailable$);
  const reasoningEnabled = useSignalValue(reasoningConfig.enabled) ?? false;
  const models = useSignalValue(aiModelService.models);
  const selectedModelId = useSignalValue(aiModelService.modelId);
  const activeModelId = selectedModelId ?? aiModelService.effectiveModelId;
  const modelStatus = useSignalValue(aiModelService.status);
  const toolsConfig = useSignalValue(aiToolsConfigService.config);

  const [chipsExpanded, setChipsExpanded] = useState(false);

  const form = useForm({
    initialValues: { prompt: "" },
  });
  const formRef = useRef(form);
  formRef.current = form;

  // Restore saved draft on mount.
  useEffect(() => {
    if (!aiDraftService) return;
    let active = true;
    void aiDraftService
      .getDraft()
      .then((draft) => {
        if (active && draft.input && !formRef.current.values.prompt) {
          formRef.current.setFieldValue("prompt", draft.input);
        }
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [aiDraftService]);

  const handleInput = useCallback(
    (next: string) => {
      form.setFieldValue("prompt", next);
      if (aiDraftService) {
        void aiDraftService.setDraft({ input: next }).catch(() => {});
      }
    },
    [aiDraftService, form],
  );

  const imagePreviews = useMemo(
    () => images.map((file) => ({ file, url: URL.createObjectURL(file) })),
    [images],
  );

  useEffect(() => {
    return () => {
      for (const item of imagePreviews) URL.revokeObjectURL(item.url);
    };
  }, [imagePreviews]);

  const activeModel = useMemo(
    () => models.find((m) => m.id === activeModelId),
    [activeModelId, models],
  );
  const imageInputUnsupported =
    images.length > 0 && activeModel?.supportsVision === false;

  const generating = status === "loading" || status === "transmitting";
  const sendDisabled =
    disabled ||
    imageInputUnsupported ||
    (!form.values.prompt.trim() && images.length === 0);

  const handleSend = useCallback(
    (event?: { preventDefault?: () => void }) => {
      event?.preventDefault?.();
      if (sendDisabled || generating) return;
      const value = form.values.prompt;
      form.reset();
      if (aiDraftService) {
        void aiDraftService.setDraft({ input: "" }).catch(() => {});
      }
      void store.sendPrompt(value).then(() => onAfterSend?.());
    },
    [aiDraftService, form, generating, onAfterSend, sendDisabled, store],
  );

  const handlePaste = useCallback(
    (event: ClipboardEvent<HTMLTextAreaElement>) => {
      const items = event.clipboardData?.items;
      if (!items) return;
      const pasted: File[] = [];
      for (const item of Array.from(items)) {
        if (item.kind === "file" && item.type.startsWith("image/")) {
          const f = item.getAsFile();
          if (f) pasted.push(f);
        }
      }
      if (pasted.length > 0) {
        event.preventDefault();
        store.addImages(pasted);
      }
    },
    [store],
  );

  const visibleChips = chipsExpanded
    ? chips
    : chips.slice(0, COLLAPSED_CHIP_LIMIT);
  const hiddenCount = Math.max(0, chips.length - visibleChips.length);

  const renderChip = (chip: ChatChip) => {
    const key = getChipIdentity(chip);
    if (isDocChip(chip)) {
      return (
        <DocumentContextChip
          key={key}
          chip={chip}
          config={docDisplayConfig}
          fits={(c, tokens) => store.fitsTokenBudget(c, tokens)}
          update={(c, patch) => store.updateChip(c, patch)}
          onAdd={() => void store.addChip(chip)}
          onRemove={() => void store.removeChip(chip)}
        />
      );
    }
    if (isFileChip(chip)) {
      return (
        <ChatChipView
          key={key}
          state={chip.state}
          name={chip.file.name}
          tooltip={getChipTooltip(chip.state, chip.file.name, chip.tooltip)}
          icon={<FileIcon />}
          closeable={chip.state !== "processing"}
          onAdd={() => void store.addChip(chip)}
          onRemove={() => void store.removeChip(chip)}
        />
      );
    }
    if (isTagChip(chip)) {
      const label = docDisplayConfig.getTagTitle(chip.tagId) || chip.tagId;
      return (
        <ChatChipView
          key={key}
          state={chip.state}
          name={label}
          tooltip={getChipTooltip(chip.state, label, chip.tooltip)}
          icon={<TagIcon />}
          closeable
          onAdd={() => void store.addChip(chip)}
          onRemove={() => void store.removeChip(chip)}
        />
      );
    }
    if (isCollectionChip(chip)) {
      return (
        <ChatChipView
          key={key}
          state={chip.state}
          name={chip.collectionId}
          tooltip={getChipTooltip(chip.state, chip.collectionId, chip.tooltip)}
          icon={<CollectionsIcon />}
          closeable
          onAdd={() => void store.addChip(chip)}
          onRemove={() => void store.removeChip(chip)}
        />
      );
    }
    if (isAttachmentChip(chip)) {
      return (
        <ChatChipView
          key={key}
          state={chip.state}
          name={chip.name}
          tooltip={getChipTooltip(chip.state, chip.name, chip.tooltip)}
          icon={<AttachmentIcon />}
          closeable={chip.state !== "processing"}
          onAdd={() => void store.addChip(chip)}
          onRemove={() => void store.removeChip(chip)}
        />
      );
    }
    return (
      <ChatChipView
        key={key}
        state={chip.state}
        name={t["com.myoxus.ai.chat-panel.selected-content"]()}
        tooltip={chip.tooltip ?? ""}
        icon={<FileIcon />}
        closeable
        onAdd={() => void store.addChip(chip)}
        onRemove={() => void store.removeChip(chip)}
      />
    );
  };

  return (
    <Dropzone
      enablePointerEvents
      activateOnClick={false}
      activateOnKeyboard={false}
      accept={["image/*"]}
      disabled={disabled}
      onDrop={(files) => {
        if (!generating) store.addImages(files);
      }}
    >
      <Stack gap="xs" data-myoxus-ui-role="conversation-composer">
        {chips.length > 0 ? (
          <ChatChipsView
            hiddenCount={hiddenCount}
            onExpand={() => setChipsExpanded(true)}
          >
            {visibleChips.map(renderChip)}
          </ChatChipsView>
        ) : null}
        <ChatInputView
          value={form.values.prompt}
          quote={quote || undefined}
          images={
            imagePreviews.length > 0 ? (
              <ChatImagePreviewView
                images={imagePreviews}
                onRemove={(file) => store.removeImage(file)}
                onError={(file) => store.removeImage(file)}
              />
            ) : null
          }
          context={
            <AddContext
              disabled={disabled || generating}
              docId={store.docId}
              independentMode={independentMode}
              searchMenuConfig={searchMenuConfig}
              docDisplayConfig={docDisplayConfig}
              addChip={(chip) => store.addChip(chip)}
              addImages={(files) => store.addImages(files)}
            />
          }
          preferences={
            <ChatPreferenceMenu
              models={models}
              modelId={activeModelId}
              modelStatus={modelStatus}
              onReloadModels={() => aiModelService.reload()}
              reasoning={reasoningEnabled}
              reasoningAvailable={activeModel?.reasoningAvailable}
              searchWorkspace={Boolean(toolsConfig.searchWorkspace)}
              disabled={disabled || generating}
              onModelChange={(id) => aiModelService.setModel(id)}
              onReasoningChange={(en) => reasoningConfig.setEnabled(en)}
              onSearchChange={(en) =>
                aiToolsConfigService.setConfig({ searchWorkspace: en })
              }
            />
          }
          generating={generating}
          retrievalUnavailable={!retrievalAvailable}
          imageInputUnsupported={imageInputUnsupported}
          sendDisabled={sendDisabled}
          onInput={handleInput}
          onSend={handleSend}
          onStop={() => store.stopStream()}
          onPaste={handlePaste}
          onRemoveQuote={() => store.setSelectionContext("", "")}
        />
      </Stack>
    </Dropzone>
  );
}
