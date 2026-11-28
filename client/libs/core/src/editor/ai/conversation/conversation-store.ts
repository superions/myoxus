// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { AIToolsConfigService } from "@myoxus/core/modules/ai-button";
import type { AIModelService } from "@myoxus/core/modules/ai-button/services/models";
import type {
  ContextEmbedStatus,
  ContextWorkspaceEmbeddingStatus,
  CopilotChatHistoryFragment,
  UpdateChatSessionInput,
} from "@myoxus/graphql";
import type { I18nInstance } from "@myoxus/i18n";
import { batch, signal } from "@preact/signals-core";
import type { NotificationService } from "@virgultum/editor/shared/services";
import type { EditorHost } from "@virgultum/editor/std";
import { nanoid } from "nanoid";

import {
  type AIError,
  AIProvider,
  type CopilotClient,
  mapCopilotError,
  mergeStreamObjects,
  type PromptKey,
} from "../engine";
import { resolveRetryTarget } from "../utils/chat-turn";
import {
  type ChatChip,
  type ChatMessage,
  type ChatStatus,
  type DocDisplayConfig,
  getChipIdentity,
  type HistoryMessage,
  isAttachmentChip,
  isChatMessage,
  isCollectionChip,
  isDocChip,
  isFileChip,
  isTagChip,
  MAX_CHAT_IMAGE_COUNT,
  MAX_DOC_CONTEXT_TOKENS,
  StreamObjectSchema,
} from "./types";

const CHAT_PROMPT_KEY: PromptKey = "Chat With Myoxus AI";

export interface ConversationStoreHostOptions {
  workspaceId: string;
  docId?: string;
  independentMode?: boolean;
  client?: CopilotClient;
  docDisplayConfig: DocDisplayConfig;
  aiToolsConfigService: AIToolsConfigService;
  aiModelService: AIModelService;
  notificationService?: NotificationService;
  getHost?: () => EditorHost | null | undefined;
  isReasoningEnabled?: () => boolean;
}

/**
 * Extracts and strips a one-shot `sessionId` query parameter from a search
 * string without mutating unrelated parameters.
 */
export function consumeSessionIdFromSearch(search: string): {
  sessionId: string | null;
  nextSearch: string;
} {
  const params = new URLSearchParams(search);
  const raw = params.get("sessionId")?.trim() || null;
  if (!raw) return { sessionId: null, nextSearch: search };
  params.delete("sessionId");
  const rest = params.toString();
  return { sessionId: raw, nextSearch: rest ? `?${rest}` : "" };
}

function appendStreamChunk(
  list: readonly HistoryMessage[],
  chunk: string,
): HistoryMessage[] {
  const next = list.slice();
  const tail = next.at(-1);
  if (!tail || !isChatMessage(tail)) return next;
  try {
    const parsed = StreamObjectSchema.parse(JSON.parse(chunk));
    next[next.length - 1] = {
      ...tail,
      streamObjects: mergeStreamObjects([
        ...(tail.streamObjects ?? []),
        parsed,
      ]),
    };
  } catch {
    next[next.length - 1] = { ...tail, content: tail.content + chunk };
  }
  return next;
}

/**
 * Unified `@preact/signals-core` conversation state engine shared across
 * document sidebar chat, standalone `/chat`, and AI chat block peek.
 */
export class ConversationSessionStore {
  readonly session$ = signal<CopilotChatHistoryFragment | null>(null);
  readonly messages$ = signal<HistoryMessage[]>([]);
  readonly status$ = signal<ChatStatus>("idle");
  readonly error$ = signal<AIError | null>(null);
  readonly chips$ = signal<ChatChip[]>([]);
  readonly images$ = signal<File[]>([]);
  readonly quote$ = signal<string>("");
  readonly markdown$ = signal<string>("");
  readonly retrievalAvailable$ = signal<boolean>(true);
  readonly loadingSession$ = signal<boolean>(false);
  readonly sessionError$ = signal<boolean>(false);
  readonly embeddingProgress$ = signal<[number, number]>([0, 0]);

  private streamAbort: AbortController | null = null;
  private pollAbort: AbortController | null = null;
  private embeddingAbort: AbortController | null = null;
  private contextId: string | null = null;
  private requestSeq = 0;
  private disposed = false;

  constructor(private readonly opts: ConversationStoreHostOptions) {}

  get workspaceId(): string {
    return this.opts.workspaceId;
  }

  get docId(): string | undefined {
    return this.opts.docId;
  }

  private nextSeq(): number {
    this.requestSeq += 1;
    return this.requestSeq;
  }

  private isLive(seq: number): boolean {
    return !this.disposed && seq === this.requestSeq;
  }

  private async fetchSessionById(
    sessionId: string,
  ): Promise<CopilotChatHistoryFragment | null> {
    if (this.opts.client) {
      return this.opts.client.getSession(this.workspaceId, sessionId);
    }
    return (
      (await AIProvider.session?.getSession(this.workspaceId, sessionId)) ??
      null
    );
  }

  private async fetchLatestOrPinned(
    pinnedOnly: boolean,
  ): Promise<CopilotChatHistoryFragment | null> {
    if (this.opts.client) {
      const list = await this.opts.client.getSessions(
        this.workspaceId,
        {},
        this.opts.independentMode ? undefined : this.docId,
        pinnedOnly ? { pinned: true, limit: 1 } : { limit: 1 },
      );
      return list[0] ?? null;
    }
    const list = await AIProvider.session?.getSessions(
      this.workspaceId,
      this.opts.independentMode ? undefined : this.docId,
      pinnedOnly ? { pinned: true, limit: 1 } : { limit: 1 },
    );
    return list?.[0] ?? null;
  }

  /** Hydrates an explicit session ID, pinned session, or starts a fresh blank thread. */
  async hydrate(requestedSessionId?: string | null): Promise<void> {
    const seq = this.nextSeq();
    batch(() => {
      this.loadingSession$.value = true;
      this.sessionError$.value = false;
    });

    try {
      let resolved: CopilotChatHistoryFragment | null = null;
      if (requestedSessionId) {
        resolved = await this.fetchSessionById(requestedSessionId);
      } else {
        resolved = await this.fetchLatestOrPinned(
          Boolean(this.opts.independentMode),
        );
      }
      if (!this.isLive(seq)) return;
      this.applySession(resolved);
    } catch {
      if (!this.isLive(seq)) return;
      batch(() => {
        this.sessionError$.value = true;
        this.loadingSession$.value = false;
      });
    }
  }

  /** Applies an already loaded session snapshot (or clears to a blank draft). */
  applySession(next: CopilotChatHistoryFragment | null): void {
    this.stopStream();
    this.stopPolling();
    this.contextId = null;
    const rawMessages = (next?.messages ?? []) as HistoryMessage[];
    batch(() => {
      this.session$.value = next;
      this.messages$.value = rawMessages;
      this.status$.value = "idle";
      this.error$.value = null;
      this.loadingSession$.value = false;
      this.sessionError$.value = false;
    });
    if (next?.sessionId) {
      void this.syncContextChipsFromServer(next.sessionId);
    } else {
      this.chips$.value = this.defaultCandidateChips();
    }
  }

  private defaultCandidateChips(): ChatChip[] {
    if (this.opts.independentMode || !this.docId) return [];
    return [{ docId: this.docId, state: "candidate" }];
  }

  /** Creates a server Copilot session lazily when the first prompt or chip needs one. */
  async ensureSession(): Promise<CopilotChatHistoryFragment | null> {
    if (this.session$.value) return this.session$.value;
    const payload = {
      workspaceId: this.workspaceId,
      docId: this.opts.independentMode ? undefined : this.docId,
      promptName: CHAT_PROMPT_KEY,
    };
    const created = this.opts.client
      ? await this.opts.client.createSessionWithHistory(payload)
      : await AIProvider.session?.createSessionWithHistory(payload);
    if (!created || this.disposed) return null;
    this.session$.value = created;
    return created;
  }

  /** Resets to a brand-new conversation thread without deleting previous history. */
  startNewThread(): void {
    this.nextSeq();
    this.applySession(null);
    batch(() => {
      this.images$.value = [];
      this.quote$.value = "";
      this.markdown$.value = "";
    });
  }

  async openSession(sessionId: string): Promise<void> {
    await this.hydrate(sessionId);
  }

  async togglePin(): Promise<void> {
    const active = this.session$.value;
    if (!active) return;
    const nextPinned = !active.pinned;
    const patch: UpdateChatSessionInput = {
      sessionId: active.sessionId,
      pinned: nextPinned,
    };
    if (this.opts.client) {
      await this.opts.client.updateSession(patch);
    } else {
      await AIProvider.session?.updateSession(patch);
    }
    if (!this.disposed && this.session$.value?.sessionId === active.sessionId) {
      this.session$.value = { ...active, pinned: nextPinned };
    }
  }

  async deleteSession(
    target: VirgultumPresets.AIRecentSession,
    t: I18nInstance,
  ): Promise<boolean> {
    const notif = this.opts.notificationService;
    if (notif) {
      const ok = await notif.confirm({
        title: t["com.myoxus.ai.chat-panel.session.delete.confirm.title"](),
        message: t["com.myoxus.ai.chat-panel.session.delete.confirm.message"](),
        confirmText: t["Delete"](),
        cancelText: t["Cancel"](),
      });
      if (!ok) return false;
    }
    if (this.opts.client) {
      await this.opts.client.cleanupSessions({
        workspaceId: target.workspaceId,
        docId: target.docId || undefined,
        sessionIds: [target.sessionId],
      });
    } else {
      await AIProvider.histories?.cleanup(
        target.workspaceId,
        target.docId || undefined,
        [target.sessionId],
      );
    }
    if (this.session$.value?.sessionId === target.sessionId) {
      this.startNewThread();
    }
    return true;
  }

  async clearActiveHistory(): Promise<void> {
    const active = this.session$.value;
    if (!active) return;
    if (this.opts.client) {
      await this.opts.client.cleanupSessions({
        workspaceId: active.workspaceId,
        docId: active.docId || undefined,
        sessionIds: [active.sessionId],
      });
    } else {
      await AIProvider.histories?.cleanup(
        active.workspaceId,
        active.docId || undefined,
        [active.sessionId],
      );
    }
    this.startNewThread();
  }

  // -------------------------------------------------------------------------
  // Context chips & CP-B06 attachment queue
  // -------------------------------------------------------------------------

  private async ensureContextId(): Promise<string | null> {
    if (this.contextId) return this.contextId;
    const sess = await this.ensureSession();
    if (!sess) return null;
    const existing = await AIProvider.context?.getContextId(
      this.workspaceId,
      sess.sessionId,
    );
    if (existing) {
      this.contextId = existing;
      return existing;
    }
    const created = await AIProvider.context?.createContext(
      this.workspaceId,
      sess.sessionId,
    );
    this.contextId = created ?? null;
    return this.contextId;
  }

  private async syncContextChipsFromServer(sessionId: string): Promise<void> {
    const ctxId = await AIProvider.context?.getContextId(
      this.workspaceId,
      sessionId,
    );
    if (
      !ctxId ||
      this.disposed ||
      this.session$.value?.sessionId !== sessionId
    ) {
      this.chips$.value = this.defaultCandidateChips();
      return;
    }
    this.contextId = ctxId;
    const snap = await AIProvider.context?.getContextDocsAndFiles(
      this.workspaceId,
      sessionId,
      ctxId,
    );
    if (!snap || this.disposed) return;
    const restored: ChatChip[] = [
      ...(snap.docs ?? []).map((d): ChatChip => ({
        docId: d.id,
        state: d.status ?? "finished",
        createdAt: d.createdAt,
      })),
      ...(snap.files ?? []).map((f): ChatChip => ({
        file: new File([], f.name, { type: f.mimeType }),
        fileId: f.id,
        blobId: f.blobId,
        state: f.status,
        tooltip: f.error,
        createdAt: f.createdAt,
      })),
      ...(snap.tags ?? []).map((tag): ChatChip => ({
        tagId: tag.id,
        state: "finished",
        createdAt: tag.createdAt,
      })),
      ...(snap.collections ?? []).map((col): ChatChip => ({
        collectionId: col.id,
        state: "finished",
        createdAt: col.createdAt,
      })),
    ];
    this.chips$.value =
      restored.length > 0 ? restored : this.defaultCandidateChips();
  }

  fitsTokenBudget(target: ChatChip, tokens: number): boolean {
    const targetKey = getChipIdentity(target);
    let total = tokens;
    for (const chip of this.chips$.value) {
      if (isDocChip(chip) && getChipIdentity(chip) !== targetKey) {
        total += chip.tokenCount ?? 0;
      }
    }
    return total <= MAX_DOC_CONTEXT_TOKENS;
  }

  updateChip(target: ChatChip, patch: Partial<ChatChip>): void {
    const key = getChipIdentity(target);
    this.chips$.value = this.chips$.value.map((chip) =>
      getChipIdentity(chip) === key
        ? ({ ...chip, ...patch } as ChatChip)
        : chip,
    );
  }

  async addChip(chip: ChatChip): Promise<void> {
    const key = getChipIdentity(chip);
    const existing = this.chips$.value.find((c) => getChipIdentity(c) === key);
    if (existing && existing.state !== "candidate") return;

    const activating: ChatChip = {
      ...chip,
      state:
        isFileChip(chip) || isAttachmentChip(chip) ? "processing" : "finished",
      createdAt: Date.now(),
    };

    if (existing) {
      this.updateChip(existing, activating);
    } else {
      this.chips$.value = [...this.chips$.value, activating];
    }

    if (isFileChip(chip)) {
      try {
        const ctxId = await this.ensureContextId();
        if (!ctxId || !AIProvider.context)
          throw new Error("Context unavailable");
        const uploaded = await AIProvider.context.addContextFile(chip.file, {
          contextId: ctxId,
        });
        this.updateChip(activating, {
          fileId: uploaded.id,
          blobId: uploaded.blobId,
          state: uploaded.status,
        });
        this.startContextPolling();
      } catch (err) {
        this.updateChip(activating, {
          state: "failed",
          tooltip: err instanceof Error ? err.message : undefined,
        });
      }
    } else if (isTagChip(chip)) {
      const ctxId = await this.ensureContextId();
      if (ctxId) {
        await AIProvider.context?.addContextTag({
          contextId: ctxId,
          tagId: chip.tagId,
          docIds: this.opts.docDisplayConfig.getTagPageIds(chip.tagId),
        });
      }
    } else if (isCollectionChip(chip)) {
      const ctxId = await this.ensureContextId();
      if (ctxId) {
        await AIProvider.context?.addContextCollection({
          contextId: ctxId,
          collectionId: chip.collectionId,
          docIds: this.opts.docDisplayConfig.getCollectionPageIds(
            chip.collectionId,
          ),
        });
      }
    }
  }

  async removeChip(chip: ChatChip): Promise<void> {
    const key = getChipIdentity(chip);
    this.chips$.value = this.chips$.value.filter(
      (c) => getChipIdentity(c) !== key,
    );
    const ctxId = this.contextId;
    if (!ctxId || !AIProvider.context) return;
    if (isDocChip(chip)) {
      await AIProvider.context.removeContextDoc({
        contextId: ctxId,
        docId: chip.docId,
      });
    } else if (isFileChip(chip) && chip.fileId) {
      await AIProvider.context.removeContextFile({
        contextId: ctxId,
        fileId: chip.fileId,
      });
    } else if (isTagChip(chip)) {
      await AIProvider.context.removeContextTag({
        contextId: ctxId,
        tagId: chip.tagId,
      });
    } else if (isCollectionChip(chip)) {
      await AIProvider.context.removeContextCollection({
        contextId: ctxId,
        collectionId: chip.collectionId,
      });
    }
  }

  addImages(files: File[]): void {
    const valid = files.filter((f) => f.type.startsWith("image/"));
    if (valid.length === 0) return;
    const room = Math.max(0, MAX_CHAT_IMAGE_COUNT - this.images$.value.length);
    if (room === 0) return;
    this.images$.value = [...this.images$.value, ...valid.slice(0, room)];
  }

  removeImage(file: File): void {
    this.images$.value = this.images$.value.filter((item) => item !== file);
  }

  setSelectionContext(quote: string, markdown?: string): void {
    batch(() => {
      this.quote$.value = quote;
      this.markdown$.value = markdown ?? quote;
    });
  }

  private startContextPolling(): void {
    const sid = this.session$.value?.sessionId;
    const ctxId = this.contextId;
    if (!sid || !ctxId || !AIProvider.context) return;
    this.stopPolling();
    const ac = new AbortController();
    this.pollAbort = ac;
    void AIProvider.context
      .pollContextDocsAndFiles(
        this.workspaceId,
        sid,
        ctxId,
        (snap) => {
          if (ac.signal.aborted || this.disposed) return;
          const byId = new Map<
            string,
            { status?: ContextEmbedStatus | null; error?: string | null }
          >();
          for (const d of snap.docs ?? []) byId.set(d.id, d);
          for (const f of snap.files ?? []) byId.set(f.id, f);
          for (const b of snap.blobs ?? []) byId.set(b.id, b);
          let done = 0;
          let total = 0;
          for (const item of byId.values()) {
            total += 1;
            if (item.status === "finished") done += 1;
          }
          batch(() => {
            this.embeddingProgress$.value = [done, total];
            this.chips$.value = this.chips$.value.map((chip) => {
              const id = isDocChip(chip)
                ? chip.docId
                : isFileChip(chip)
                  ? chip.fileId
                  : isAttachmentChip(chip)
                    ? chip.sourceId
                    : undefined;
              const match = id ? byId.get(id) : undefined;
              if (!match?.status) return chip;
              return {
                ...chip,
                state: match.status,
                tooltip: match.error ?? chip.tooltip,
              };
            });
          });
        },
        ac.signal,
      )
      .catch(() => {});
  }

  startEmbeddingMonitor(): void {
    this.embeddingAbort?.abort();
    const ac = new AbortController();
    this.embeddingAbort = ac;
    void AIProvider.context
      ?.pollEmbeddingStatus(
        this.workspaceId,
        (s: ContextWorkspaceEmbeddingStatus) => {
          if (!ac.signal.aborted && !this.disposed && !s.available) {
            this.retrievalAvailable$.value = false;
          }
        },
        ac.signal,
      )
      .catch(() => {});
  }

  // -------------------------------------------------------------------------
  // SSE Streaming, Stop & Retry
  // -------------------------------------------------------------------------

  private collectActiveContexts() {
    const docs: VirgultumPresets.AIDocContextOption[] = [];
    const files: VirgultumPresets.AIFileContextOption[] = [];
    const cfg = this.opts.docDisplayConfig;
    for (const chip of this.chips$.value) {
      if (chip.state === "candidate") continue;
      if (isDocChip(chip)) {
        const meta = cfg.getDocMeta(chip.docId);
        docs.push({
          docId: chip.docId,
          docTitle: cfg.getTitle(chip.docId),
          docContent: chip.markdown?.value ?? "",
          tags: meta?.tags?.map((id) => cfg.getTagTitle(id)).join(",") ?? "",
          createDate: meta?.createDate
            ? new Date(meta.createDate).toISOString()
            : "",
          updatedDate: meta?.updatedDate
            ? new Date(meta.updatedDate).toISOString()
            : "",
        });
      } else if (isFileChip(chip) && chip.blobId && chip.state === "finished") {
        files.push({
          blobId: chip.blobId,
          fileName: chip.file.name,
          fileType: chip.file.type,
          fileContent: "",
        });
      } else if (isAttachmentChip(chip) && chip.state === "finished") {
        files.push({
          blobId: chip.sourceId,
          fileName: chip.name,
          fileType: "",
          fileContent: "",
        });
      }
    }
    const selectedMarkdown = this.markdown$.value.trim() || undefined;
    const selectedDocIds = docs.map((d) => d.docId);
    return {
      ...(docs.length ? { docs } : {}),
      ...(files.length ? { files } : {}),
      ...(selectedMarkdown ? { selectedMarkdown } : {}),
      ...(selectedDocIds.length ? { selectedDocIds } : {}),
    };
  }

  async sendPrompt(rawText: string): Promise<void> {
    const text = rawText.trim();
    const pendingImages = this.images$.value;
    if (!text && pendingImages.length === 0) return;
    if (
      this.status$.value === "loading" ||
      this.status$.value === "transmitting"
    ) {
      return;
    }

    const session = await this.ensureSession();
    if (!session) return;

    const userMsg: ChatMessage = {
      id: nanoid(),
      role: "user",
      content: text,
      createdAt: new Date().toISOString(),
    };
    const placeholder: ChatMessage = {
      id: nanoid(),
      role: "assistant",
      content: "",
      createdAt: new Date().toISOString(),
      streamObjects: [],
    };
    const contexts = this.collectActiveContexts();

    batch(() => {
      this.messages$.value = [...this.messages$.value, userMsg, placeholder];
      this.images$.value = [];
      this.quote$.value = "";
      this.markdown$.value = "";
      this.error$.value = null;
      this.status$.value = "loading";
    });

    await this.streamResponse({
      sessionId: session.sessionId,
      input: text,
      attachments: pendingImages,
      contexts,
    });
  }

  async retryLastTurn(_messageId?: string): Promise<void> {
    const session = this.session$.value;
    if (!session) return;
    const chats = await AIProvider.histories?.chats(
      this.workspaceId,
      this.opts.independentMode ? undefined : this.docId,
      { sessionId: session.sessionId },
    );
    const stored =
      (chats?.find((c) => c.sessionId === session.sessionId)?.messages as
        ChatMessage[] | undefined) ?? this.messages$.value;

    const target = resolveRetryTarget(this.messages$.value, stored);
    const trimmed = this.messages$.value.slice(0, -1);
    const placeholder: ChatMessage = {
      id: nanoid(),
      role: "assistant",
      content: "",
      createdAt: new Date().toISOString(),
      streamObjects: [],
    };
    batch(() => {
      this.messages$.value = [...trimmed, placeholder];
      this.error$.value = null;
      this.status$.value = "loading";
    });

    await this.streamResponse({
      sessionId: session.sessionId,
      input: target.user.content,
      retry: true,
      messageId: target.user.id,
      responseId: target.response?.id,
      expectedStreamId: target.expectedStreamId,
      contexts: this.collectActiveContexts(),
    });
  }

  private async streamResponse(args: {
    sessionId: string;
    input: string;
    attachments?: File[];
    retry?: boolean;
    messageId?: string;
    responseId?: string;
    expectedStreamId?: string;
    contexts: ReturnType<ConversationSessionStore["collectActiveContexts"]>;
  }): Promise<void> {
    this.stopStream();
    const ac = new AbortController();
    this.streamAbort = ac;

    try {
      const chatAction = AIProvider.actions.chat;
      if (!chatAction) throw new Error("Copilot chat action unavailable");
      const stream = chatAction({
        workspaceId: this.workspaceId,
        docId: this.opts.independentMode ? undefined : this.docId,
        sessionId: args.sessionId,
        input: args.input,
        attachments: args.attachments,
        stream: true,
        retry: args.retry,
        messageId: args.messageId,
        responseId: args.responseId,
        expectedStreamId: args.expectedStreamId,
        signal: ac.signal,
        isRootSession: Boolean(this.opts.independentMode),
        reasoning: this.opts.isReasoningEnabled?.() ?? false,
        toolsConfig: this.opts.aiToolsConfigService.config.value,
        modelId: this.opts.aiModelService.effectiveModelId,
        host: this.opts.getHost?.() ?? undefined,
        contexts: args.contexts,
        onRetrievalStatus: (available) => {
          if (!this.disposed) this.retrievalAvailable$.value = available;
        },
      });

      this.status$.value = "transmitting";
      for await (const chunk of stream) {
        if (ac.signal.aborted || this.disposed) break;
        this.messages$.value = appendStreamChunk(this.messages$.value, chunk);
      }

      if (!this.disposed) {
        this.status$.value = "success";
        await this.reconcileServerMessages(args.sessionId);
      }
    } catch (err) {
      if (ac.signal.aborted || this.disposed) {
        if (!this.disposed) this.status$.value = "idle";
        return;
      }
      batch(() => {
        this.error$.value = mapCopilotError(err);
        this.status$.value = "error";
      });
    } finally {
      if (this.streamAbort === ac) this.streamAbort = null;
    }
  }

  private async reconcileServerMessages(sessionId: string): Promise<void> {
    try {
      const chats = await AIProvider.histories?.chats(
        this.workspaceId,
        this.opts.independentMode ? undefined : this.docId,
        { sessionId },
      );
      const matched = chats?.find((c) => c.sessionId === sessionId);
      if (
        matched &&
        !this.disposed &&
        this.session$.value?.sessionId === sessionId
      ) {
        this.session$.value = matched;
        if (matched.messages?.length) {
          this.messages$.value = matched.messages as HistoryMessage[];
        }
      }
    } catch {
      // Non-fatal: streamed messages remain visible even if reconciliation fails.
    }
  }

  stopStream(): void {
    this.streamAbort?.abort();
    this.streamAbort = null;
    if (
      !this.disposed &&
      (this.status$.value === "loading" ||
        this.status$.value === "transmitting")
    ) {
      this.status$.value = "idle";
    }
  }

  private stopPolling(): void {
    this.pollAbort?.abort();
    this.pollAbort = null;
  }

  dispose(): void {
    this.disposed = true;
    this.stopStream();
    this.stopPolling();
    this.embeddingAbort?.abort();
    this.embeddingAbort = null;
  }
}
