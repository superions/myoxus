// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { TagMeta } from "@myoxus/core/components/page-list";
import type {
  AIDraftService,
  AIToolsConfigService,
} from "@myoxus/core/modules/ai-button";
import {
  type AIModelService,
  resolveModelReasoningLevels,
} from "@myoxus/core/modules/ai-button/services/models";
import { useSignalValue } from "@myoxus/core/modules/doc-info/utils";
import { useI18n } from "@myoxus/i18n";
import {
  AttachmentIcon,
  CollectionsIcon,
  FileIcon,
  TagIcon,
} from "@myoxus/icons/react";
import {
  Card,
  Dropzone,
  type FileRejection,
  notify,
  Stack,
  useForm,
} from "@myoxus/ui-facade";
import { signal, type Signal } from "@preact/signals-core";
import {
  type ClipboardEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  AddContext,
  ContextSuggestions,
} from "../components/ai-chat-chips/context-options";
import { DocumentContextChip } from "../components/ai-chat-chips/document-context-chip";
import {
  ChatChipsView,
  ChatChipView,
  ChatImagePreviewView,
  SelectionContextChip,
} from "../components/ai-chat-chips/view";
import { ChatPreferenceMenu } from "../components/ai-chat-input/preference-menu";
import {
  type ChatInputNotice,
  ChatInputView,
} from "../components/ai-chat-input/view";
import {
  type ConversationSessionStore,
  isSelectedModelVisionReady,
} from "./conversation-store";
import {
  type AIReasoningConfig,
  type ChatChip,
  type DocChip,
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
const MAX_CANDIDATES = 3;
const MAX_CONTEXT_FILE_SIZE_BYTES = 50 * 1024 * 1024;
const COMPOSER_DROPZONE_ACCEPT = {
  "image/*": [],
  "application/pdf": [".pdf"],
  "text/plain": [".txt", ".md"],
  "text/csv": [".csv"],
};

const EMPTY_TAG_LIST: TagMeta[] = [];
const EMPTY_COLLECTION_LIST: Array<{ id: string; name: string }> = [];
const EMPTY_REF_LIST: Array<{ docId: string; title: string }> = [];
const EMPTY_TAGS = signal<TagMeta[]>(EMPTY_TAG_LIST);
const EMPTY_COLLECTIONS = signal<Array<{ id: string; name: string }>>(
  EMPTY_COLLECTION_LIST,
);
const EMPTY_REFS =
  signal<Array<{ docId: string; title: string }>>(EMPTY_REF_LIST);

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
 * `Card`, `Dropzone`, and `ConversationSessionStore` signals.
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
  const sessionId = useSignalValue(store.session$)?.sessionId;
  const chips = useSignalValue(store.chips$);
  const images = useSignalValue(store.images$);
  const quote = useSignalValue(store.quote$);
  const selectionSourceDocId = useSignalValue(store.selectionSourceDocId$);
  const pendingDraft = useSignalValue(store.pendingDraft$);
  const retrievalAvailable = useSignalValue(store.retrievalAvailable$);
  const nativeSearchAvailable = useSignalValue(store.nativeSearchAvailable$);
  const semanticSearchState = useSignalValue(store.semanticSearchState$);
  const searchPermissionDenied = useSignalValue(store.searchPermissionDenied$);
  const streamToolsSupported = useSignalValue(store.streamToolsSupported$);
  const streamAvailableTools = useSignalValue(store.streamAvailableTools$);
  const reasoningEnabled = useSignalValue(reasoningConfig.enabled) ?? false;
  const reasoningLevel = useSignalValue(reasoningConfig.level);
  const models = useSignalValue(aiModelService.models);
  const selectedModelId = useSignalValue(aiModelService.modelId);
  const activeModelId = selectedModelId ?? aiModelService.effectiveModelId;
  const modelStatus = useSignalValue(aiModelService.status);
  const toolsConfig = useSignalValue(aiToolsConfigService.config);

  const composerRef = useRef<HTMLDivElement | null>(null);
  const [chipsExpanded, setChipsExpanded] = useState(false);
  const [draggingFiles, setDraggingFiles] = useState(false);
  const [imagePreviewError, setImagePreviewError] = useState(false);

  useEffect(() => {
    setImagePreviewError(false);
  }, [sessionId, store]);

  const addComposerImages = useCallback(
    (files: File[]) => {
      setImagePreviewError(false);
      store.addImages(files);
    },
    [store],
  );

  const [tagsSignal, setTagsSignal] = useState<Signal<TagMeta[]>>(EMPTY_TAGS);
  const [collectionsSignal, setCollectionsSignal] =
    useState<Signal<Array<{ id: string; name: string }>>>(EMPTY_COLLECTIONS);
  const [referenceDocsSignal, setReferenceDocsSignal] =
    useState<Signal<Array<{ docId: string; title: string }>>>(EMPTY_REFS);
  const refCleanupRef = useRef<(() => void) | null>(null);
  const prevDocIdsKeyRef = useRef<string>("");

  useEffect(() => {
    const tagsSource = docDisplayConfig.getTags();
    const collectionsSource = docDisplayConfig.getCollections();
    setTagsSignal(tagsSource.signal);
    setCollectionsSignal(collectionsSource.signal);
    return () => {
      tagsSource.cleanup();
      collectionsSource.cleanup();
    };
  }, [docDisplayConfig]);

  const activeDocIds = useMemo(
    () =>
      chips
        .filter(isDocChip)
        .filter((chip) => chip.state !== "candidate")
        .map((chip) => chip.docId),
    [chips],
  );
  const activeDocIdsKey = activeDocIds.join(",");

  useEffect(() => {
    if (activeDocIdsKey === prevDocIdsKeyRef.current && refCleanupRef.current) {
      return;
    }
    prevDocIdsKeyRef.current = activeDocIdsKey;
    const docsSource = docDisplayConfig.getReferenceDocs(activeDocIds);
    refCleanupRef.current?.();
    setReferenceDocsSignal(docsSource.signal);
    refCleanupRef.current = docsSource.cleanup;
  }, [activeDocIds, activeDocIdsKey, docDisplayConfig]);

  useEffect(
    () => () => {
      refCleanupRef.current?.();
      refCleanupRef.current = null;
      prevDocIdsKeyRef.current = "";
    },
    [docDisplayConfig],
  );

  const tags = useSignalValue(tagsSignal) ?? EMPTY_TAG_LIST;
  const collections =
    useSignalValue(collectionsSignal) ?? EMPTY_COLLECTION_LIST;
  const referenceDocs = useSignalValue(referenceDocsSignal) ?? EMPTY_REF_LIST;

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

  // Apply one-shot prefilled drafts (e.g., "Continue in chat").
  useEffect(() => {
    if (pendingDraft === null) return;
    const consumed = store.consumePendingDraft();
    if (consumed !== null) {
      formRef.current.setFieldValue("prompt", consumed);
      if (aiDraftService) {
        void aiDraftService.setDraft({ input: consumed }).catch(() => {});
      }
    }
  }, [aiDraftService, pendingDraft, store]);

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
    images.length > 0 &&
    !isSelectedModelVisionReady(modelStatus, models, activeModelId);
  const modelToolsSupported =
    modelStatus === "ready" && activeModel
      ? activeModel.supportsTools
      : streamToolsSupported;
  const availableTools =
    modelStatus === "ready" && activeModel
      ? (activeModel.availableTools ?? [])
      : (streamAvailableTools ?? []);
  const reasoningLevels = useMemo(
    () => resolveModelReasoningLevels(activeModel),
    [activeModel],
  );

  const imageNotice: ChatInputNotice | null = useMemo(
    () =>
      imagePreviewError
        ? {
            testId: "chat-image-preview-error",
            message: t["com.myoxus.ai.chat-panel.image-preview-failed"](),
            color: "myoxusWarning",
            onDismiss: () => setImagePreviewError(false),
          }
        : null,
    [imagePreviewError, t],
  );

  const hasTextSelection = Boolean(quote.trim());
  const selectionSourceTitle = useMemo(() => {
    const sourceId = selectionSourceDocId ?? store.docId;
    if (!sourceId) return undefined;
    const resolved = docDisplayConfig.getTitle(sourceId).trim();
    return resolved || undefined;
  }, [docDisplayConfig, selectionSourceDocId, store.docId]);
  const selectionChipLabel = selectionSourceTitle
    ? t["com.myoxus.ai.chat-panel.text-selection-from"]({
        title: selectionSourceTitle,
      })
    : t["com.myoxus.ai.chat-panel.text-selection"]();

  const searchNotice: ChatInputNotice | null = useMemo(() => {
    if (searchPermissionDenied) {
      return {
        testId: "chat-workspace-search-permission-denied",
        message:
          t["com.myoxus.ai.chat-panel.workspace-search-permission-denied"](),
        color: "myoxusError",
      };
    }
    if (toolsConfig.searchWorkspace === false) return null;
    if (modelToolsSupported === false) {
      return {
        testId: "chat-model-tools-disabled",
        message:
          semanticSearchState === "available"
            ? t[
                "com.myoxus.ai.chat-panel.model-tools-disabled-semantic-active"
              ]()
            : t["com.myoxus.ai.chat-panel.model-tools-disabled"](),
        color: "myoxusInfo",
      };
    }
    // Native full-text search (search_docs) works without embeddings; never show
    // a blanket workspace-search outage warning merely because embeddings are unconfigured.
    const bothSearchPathsUnavailable =
      (nativeSearchAvailable === false &&
        semanticSearchState !== "available" &&
        semanticSearchState !== "unknown") ||
      (nativeSearchAvailable === null &&
        !retrievalAvailable &&
        semanticSearchState !== "unconfigured" &&
        semanticSearchState !== "processing");
    if (bothSearchPathsUnavailable) {
      return {
        testId: "chat-workspace-search-unavailable",
        message: t["com.myoxus.ai.chat-panel.workspace-search-unavailable"](),
        color: "myoxusWarning",
      };
    }
    return null;
  }, [
    modelToolsSupported,
    nativeSearchAvailable,
    retrievalAvailable,
    searchPermissionDenied,
    semanticSearchState,
    t,
    toolsConfig.searchWorkspace,
  ]);

  const isContextProcessing = chips.some((c) => c.state === "processing");
  const generating = status === "loading" || status === "transmitting";
  const sendDisabled =
    disabled ||
    isContextProcessing ||
    imageInputUnsupported ||
    (!form.values.prompt.trim() && images.length === 0);

  const handleSend = useCallback(
    (event?: { preventDefault?: () => void }) => {
      event?.preventDefault?.();
      if (sendDisabled || generating) return;
      const value = form.values.prompt;
      void store
        .sendPrompt(value, {
          onAck: () => {
            formRef.current.reset();
            if (aiDraftService) {
              void aiDraftService.setDraft({ input: "" }).catch(() => {});
            }
          },
        })
        .then((sent) => {
          if (sent) onAfterSend?.();
        });
    },
    [
      aiDraftService,
      form.values.prompt,
      generating,
      onAfterSend,
      sendDisabled,
      store,
    ],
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
        addComposerImages(pasted);
      }
    },
    [addComposerImages],
  );

  const handleDropFiles = useCallback(
    (files: File[]) => {
      setDraggingFiles(false);
      if (disabled || generating) return;
      const imageFiles = files.filter((f) => f.type.startsWith("image/"));
      if (imageFiles.length > 0) addComposerImages(imageFiles);
      const contextFiles = files.filter((f) => !f.type.startsWith("image/"));
      void Promise.all(
        contextFiles.map(async (file) => {
          if (file.size > MAX_CONTEXT_FILE_SIZE_BYTES) {
            notify({
              title: t["com.myoxus.ai.chat-panel.file-too-large"]({
                name: file.name,
              }),
            });
            return;
          }
          await store.addChip({ file, state: "processing" });
        }),
      );
    },
    [addComposerImages, disabled, generating, store, t],
  );

  const handleRejectFiles = useCallback(
    (rejections: FileRejection[]) => {
      setDraggingFiles(false);
      if (disabled || generating) return;
      for (const rejection of rejections) {
        if (rejection.file.size > MAX_CONTEXT_FILE_SIZE_BYTES) {
          notify({
            title: t["com.myoxus.ai.chat-panel.file-too-large"]({
              name: rejection.file.name,
            }),
          });
        } else {
          notify({
            title: t["com.myoxus.common.operation-failed"](),
            message: rejection.file.name,
          });
        }
      }
    },
    [disabled, generating, t],
  );

  const actOnChip = useCallback(
    async (action: () => void | Promise<void>, removing = false) => {
      const focused = document.activeElement;
      try {
        await action();
        // Restore focus to the Add Context button if a removed chip owned focus.
        const active = document.activeElement;
        const container = composerRef.current;
        if (
          container?.isConnected &&
          (removing || (focused && !focused.isConnected)) &&
          (active === document.body || active === focused)
        ) {
          container
            .querySelector<HTMLButtonElement>(
              'button[data-testid="chat-panel-with-button"]',
            )
            ?.focus();
        }
      } catch {
        notify({ title: t["com.myoxus.ai.chat-panel.context-error"]() });
      }
    },
    [t],
  );

  const existingDocIds = useMemo(
    () => new Set(chips.filter(isDocChip).map((c) => c.docId)),
    [chips],
  );
  const candidateDocs = useMemo(
    () => referenceDocs.filter((doc) => !existingDocIds.has(doc.docId)),
    [existingDocIds, referenceDocs],
  );
  const candidateChips: DocChip[] = useMemo(
    () =>
      candidateDocs.slice(0, MAX_CANDIDATES).map((doc) => ({
        docId: doc.docId,
        state: "candidate",
      })),
    [candidateDocs],
  );
  const moreCandidateDocs = useMemo(
    () => candidateDocs.slice(MAX_CANDIDATES),
    [candidateDocs],
  );

  const allChips = useMemo(() => {
    const base = hasTextSelection
      ? chips.filter((chip) => chip.state !== "candidate")
      : chips;
    return hasTextSelection ? base : [...base, ...candidateChips];
  }, [candidateChips, chips, hasTextSelection]);
  const visibleChips = chipsExpanded
    ? allChips
    : allChips.slice(0, COLLAPSED_CHIP_LIMIT);
  const hiddenCount = Math.max(0, allChips.length - visibleChips.length);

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
          onAdd={() => void actOnChip(() => store.addChip(chip))}
          onRemove={() => void actOnChip(() => store.removeChip(chip), true)}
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
          closeable
          onAdd={() => void actOnChip(() => store.addChip(chip))}
          onRemove={() => void actOnChip(() => store.removeChip(chip), true)}
          onRetry={() => void actOnChip(() => store.retryFileChip(chip))}
        />
      );
    }
    if (isTagChip(chip)) {
      const tag = tags.find((item) => item.id === chip.tagId);
      const label =
        tag?.name || docDisplayConfig.getTagTitle(chip.tagId) || chip.tagId;
      return (
        <ChatChipView
          key={key}
          state={chip.state}
          name={label}
          tooltip={getChipTooltip(chip.state, label, chip.tooltip)}
          icon={<TagIcon />}
          tagColor={tag?.color}
          closeable
          onAdd={() => void actOnChip(() => store.addChip(chip))}
          onRemove={() => void actOnChip(() => store.removeChip(chip), true)}
        />
      );
    }
    if (isCollectionChip(chip)) {
      const collection = collections.find((c) => c.id === chip.collectionId);
      const label = collection?.name || chip.collectionId;
      return (
        <ChatChipView
          key={key}
          state={chip.state}
          name={label}
          tooltip={getChipTooltip(chip.state, label, chip.tooltip)}
          icon={<CollectionsIcon />}
          closeable
          onAdd={() => void actOnChip(() => store.addChip(chip))}
          onRemove={() => void actOnChip(() => store.removeChip(chip), true)}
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
          onAdd={() => void actOnChip(() => store.addChip(chip))}
          onRemove={() => void actOnChip(() => store.removeChip(chip), true)}
          onRetry={() => void actOnChip(() => store.retryAttachmentChip(chip))}
        />
      );
    }
    if (chip.combinedElementsMarkdown?.trim()) {
      return (
        <SelectionContextChip
          key={key}
          label={t["com.myoxus.ai.chat-panel.selected-content"]()}
          preview={chip.combinedElementsMarkdown}
          onRemove={() => void actOnChip(() => store.removeChip(chip), true)}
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
        onAdd={() => void actOnChip(() => store.addChip(chip))}
        onRemove={() => void actOnChip(() => store.removeChip(chip), true)}
      />
    );
  };

  return (
    <Card
      ref={composerRef}
      withBorder
      padding="sm"
      data-myoxus-ui-role="chat-composer"
    >
      <Dropzone
        enablePointerEvents
        activateOnClick={false}
        activateOnKeyboard={false}
        accept={COMPOSER_DROPZONE_ACCEPT}
        maxSize={MAX_CONTEXT_FILE_SIZE_BYTES}
        disabled={disabled}
        p={0}
        style={{
          borderColor: draggingFiles
            ? "var(--mantine-primary-color-filled)"
            : "transparent",
          background: "transparent",
        }}
        onDragEnter={() => {
          if (!disabled && !generating) setDraggingFiles(true);
        }}
        onDragLeave={() => setDraggingFiles(false)}
        onDrop={handleDropFiles}
        onReject={handleRejectFiles}
      >
        <Stack gap="xs" data-myoxus-ui-role="conversation-composer">
          {allChips.length > 0 || hasTextSelection ? (
            <ChatChipsView
              hiddenCount={hiddenCount}
              onExpand={() => setChipsExpanded(true)}
              renderCandidates={
                !hasTextSelection && moreCandidateDocs.length > 0
                  ? (controller) => (
                      <ContextSuggestions
                        docs={moreCandidateDocs}
                        addChip={(chip) => store.addChip(chip)}
                        config={docDisplayConfig}
                        controller={controller}
                      />
                    )
                  : undefined
              }
            >
              {hasTextSelection ? (
                <SelectionContextChip
                  label={selectionChipLabel}
                  preview={quote}
                  sourceTitle={selectionSourceTitle}
                  onRemove={() =>
                    void actOnChip(() => store.clearSelectionContext(), true)
                  }
                />
              ) : null}
              {visibleChips.map(renderChip)}
            </ChatChipsView>
          ) : null}
          <ChatInputView
            value={form.values.prompt}
            images={
              imagePreviews.length > 0 ? (
                <ChatImagePreviewView
                  images={imagePreviews}
                  onRemove={(file) => store.removeImage(file)}
                  onError={(file) => {
                    store.removeImage(file);
                    setImagePreviewError(true);
                  }}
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
                addImages={addComposerImages}
              />
            }
            preferences={
              <ChatPreferenceMenu
                models={models}
                modelId={activeModelId}
                modelStatus={modelStatus}
                onReloadModels={() => aiModelService.reload()}
                onRefreshModels={() => aiModelService.reloadSilent?.()}
                reasoning={reasoningEnabled}
                reasoningAvailable={activeModel?.reasoningAvailable}
                reasoningLevel={reasoningLevel}
                reasoningLevels={reasoningLevels}
                searchWorkspace={Boolean(
                  toolsConfig.searchWorkspace && toolsConfig.readingDocs,
                )}
                nativeSearchAvailable={nativeSearchAvailable}
                semanticSearchState={semanticSearchState}
                toolsSupported={modelToolsSupported}
                availableTools={availableTools}
                disabled={disabled || generating}
                onModelChange={(id) => aiModelService.setModel(id)}
                onReasoningChange={(en) => reasoningConfig.setEnabled(en)}
                onReasoningLevelChange={(level) =>
                  reasoningConfig.setLevel?.(level)
                }
                onSearchChange={(en) =>
                  aiToolsConfigService.setConfig({
                    searchWorkspace: en,
                    readingDocs: en,
                  })
                }
              />
            }
            generating={generating}
            searchNotice={searchNotice}
            imageNotice={imageNotice}
            imageInputUnsupported={imageInputUnsupported}
            sendDisabled={sendDisabled}
            onInput={handleInput}
            onSend={handleSend}
            onStop={() => store.stopStream()}
            onPaste={handlePaste}
          />
        </Stack>
      </Dropzone>
    </Card>
  );
}
