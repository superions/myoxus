// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { UserFriendlyError } from "@myoxus/error";
import type { AIToolsConfigService } from "@myoxus/core/modules/ai-button";
import {
  type AIModel,
  type AIModelService,
  resolveModelReasoningLevels,
} from "@myoxus/core/modules/ai-button/services/models";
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
  type AttachmentChip,
  type ChatChip,
  type ChatMessage,
  type ChatStatus,
  type DocDisplayConfig,
  type FileChip,
  getChipIdentity,
  type HistoryMessage,
  isAttachmentChip,
  isChatMessage,
  isCollectionChip,
  isDocChip,
  isFileChip,
  isSelectedContextChip,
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
  getReasoningLevel?: () => string | undefined;
  beforeSend?: () => Promise<void>;
}

/**
 * Fail-closed selected-model vision capability check shared by the composer and
 * `ConversationSessionStore.sendPrompt`. Returns `true` only when the server
 * model catalog is `"ready"` and the selected model explicitly declares
 * `supportsVision === true` (never inferred from model names).
 */
export function isSelectedModelVisionReady(
  modelStatus: "loading" | "ready" | "empty" | "error" | undefined,
  models: readonly Pick<AIModel, "id" | "supportsVision">[] | undefined,
  activeModelId: string | undefined,
): boolean {
  if (modelStatus !== "ready" || !activeModelId || !models?.length) {
    return false;
  }
  return (
    models.find((model) => model.id === activeModelId)?.supportsVision === true
  );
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
  if (!tail || !isChatMessage(tail) || tail.role !== "assistant") return next;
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

function isEmptyAssistantShell(msg: HistoryMessage | undefined): boolean {
  if (!msg || msg.role !== "assistant") return false;
  return (
    !msg.content.trim() &&
    (!msg.streamObjects || msg.streamObjects.length === 0) &&
    (!msg.attachments || msg.attachments.length === 0)
  );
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
  readonly preAckError$ = signal<boolean>(false);
  readonly chips$ = signal<ChatChip[]>([]);
  readonly images$ = signal<File[]>([]);
  readonly quote$ = signal<string>("");
  readonly markdown$ = signal<string>("");
  readonly selectionSourceDocId$ = signal<string | undefined>(undefined);
  readonly pendingDraft$ = signal<string | null>(null);
  readonly retrievalAvailable$ = signal<boolean>(true);
  readonly nativeSearchAvailable$ = signal<boolean | null>(null);
  readonly semanticSearchState$ =
    signal<VirgultumPresets.SemanticSearchState>("unknown");
  readonly searchPermissionDenied$ = signal<boolean>(false);
  readonly streamToolsSupported$ = signal<boolean | null>(null);
  readonly streamAvailableTools$ = signal<string[] | null>(null);
  readonly loadingSession$ = signal<boolean>(false);
  readonly sessionError$ = signal<boolean>(false);
  readonly embeddingProgress$ = signal<[number, number]>([0, 0]);

  private streamAbort: AbortController | null = null;
  private pollAbort: AbortController | null = null;
  private embeddingAbort: AbortController | null = null;
  private contextId: string | null = null;
  private requestSeq = 0;
  private streamSeq = 0;
  private threadEpoch = 0;
  private prepSeq = 0;
  private preparingTurnToken: number | null = null;
  private disposed = false;
  private pendingPreviewUrls: string[] = [];
  private pendingPreAckRollback:
    ((markPreAckError: boolean) => boolean) | null = null;

  constructor(private readonly opts: ConversationStoreHostOptions) {}

  get workspaceId(): string {
    return this.opts.workspaceId;
  }

  get docId(): string | undefined {
    return this.opts.docId;
  }

  /** Monotonic counter bumped whenever the active conversation thread is replaced or reset. */
  get threadVersion(): number {
    return this.threadEpoch;
  }

  private nextSeq(): number {
    this.requestSeq += 1;
    return this.requestSeq;
  }

  private isLive(seq: number): boolean {
    return !this.disposed && seq === this.requestSeq;
  }

  private revokePreviewUrls(urls: readonly string[]): void {
    if (urls.length === 0) return;
    const remainingToRemove = new Map<string, number>();
    for (const url of urls) {
      URL.revokeObjectURL(url);
      remainingToRemove.set(url, (remainingToRemove.get(url) ?? 0) + 1);
    }
    this.pendingPreviewUrls = this.pendingPreviewUrls.filter((url) => {
      const count = remainingToRemove.get(url) ?? 0;
      if (count > 0) {
        remainingToRemove.set(url, count - 1);
        return false;
      }
      return true;
    });
  }

  private revokePendingPreviewUrls(): void {
    for (const url of this.pendingPreviewUrls) {
      URL.revokeObjectURL(url);
    }
    this.pendingPreviewUrls = [];
  }

  private canSendImages(): boolean {
    const svc = this.opts.aiModelService;
    if (svc.status && svc.models) {
      const activeModelId = svc.modelId?.value ?? svc.effectiveModelId;
      return isSelectedModelVisionReady(
        svc.status.value,
        svc.models.value,
        activeModelId,
      );
    }
    return svc.supportsVision === true;
  }

  private stripEmptyTrailingAssistant(): void {
    const current = this.messages$.value;
    if (isEmptyAssistantShell(current.at(-1))) {
      this.messages$.value = current.slice(0, -1);
    }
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

  private async fetchSessions(
    docId: string | undefined,
    options: {
      pinned?: boolean;
      action?: boolean;
      fork?: boolean;
      limit?: number;
    },
  ): Promise<CopilotChatHistoryFragment[] | null> {
    if (this.opts.client) {
      return this.opts.client.getSessions(this.workspaceId, {}, docId, options);
    }
    return (
      (await AIProvider.session?.getSessions(
        this.workspaceId,
        docId,
        options,
      )) ?? null
    );
  }

  /**
   * Hydrates the initial session using the canonical priority waterfall:
   * 1. Workspace pinned session
   * 2. Explicit `requestedSessionId` from URL handoff
   * 3. Latest document chat session (`{ action: false, fork: false, limit: 1 }`)
   * 4. Fresh blank thread (`null`)
   *
   * Returns `true` if a `requestedSessionId` handoff was resolved cleanly.
   */
  async hydrate(requestedSessionId?: string | null): Promise<boolean> {
    const seq = this.nextSeq();
    batch(() => {
      this.loadingSession$.value = true;
      this.sessionError$.value = false;
    });

    try {
      const pinnedSessions = await this.fetchSessions(undefined, {
        pinned: true,
        limit: 1,
      });
      if (!this.isLive(seq)) return false;
      if (!Array.isArray(pinnedSessions)) {
        throw new Error("Session lookup unavailable");
      }

      let resolved: CopilotChatHistoryFragment | null =
        pinnedSessions[0] ?? null;
      let consumedRequested = false;

      if (!resolved && requestedSessionId) {
        const fetched = await this.fetchSessionById(requestedSessionId);
        if (!this.isLive(seq)) return false;
        if (!fetched) throw new Error("Requested conversation unavailable");
        resolved = fetched;
        consumedRequested = true;
      } else if (resolved && requestedSessionId) {
        consumedRequested = true;
      }

      if (!resolved && !this.opts.independentMode && this.docId) {
        const docSessions = await this.fetchSessions(this.docId, {
          action: false,
          fork: false,
          limit: 1,
        });
        if (!this.isLive(seq)) return false;
        if (!Array.isArray(docSessions)) {
          throw new Error("Session lookup unavailable");
        }
        resolved = docSessions[0] ?? null;
      }

      this.applySession(resolved);
      return consumedRequested;
    } catch {
      if (!this.isLive(seq)) return false;
      batch(() => {
        this.sessionError$.value = true;
        this.loadingSession$.value = false;
      });
      return false;
    }
  }

  /** Applies an already loaded session snapshot (or clears to a blank draft). */
  applySession(next: CopilotChatHistoryFragment | null): void {
    this.threadEpoch += 1;
    this.streamSeq += 1;
    this.preparingTurnToken = null;
    this.stopStream();
    this.stopPolling();
    this.revokePendingPreviewUrls();
    this.contextId = null;
    const rawMessages = (next?.messages ?? []) as HistoryMessage[];
    batch(() => {
      this.session$.value = next;
      this.messages$.value = rawMessages;
      this.status$.value = "idle";
      this.error$.value = null;
      this.preAckError$.value = false;
      this.loadingSession$.value = false;
      this.sessionError$.value = false;
      this.embeddingProgress$.value = [0, 0];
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

  /** Creates a server Copilot session lazily when the first prompt, pin, or chip needs one. */
  async ensureSession(
    extra: { pinned?: boolean } = {},
  ): Promise<CopilotChatHistoryFragment | null> {
    if (this.session$.value) return this.session$.value;
    const startEpoch = this.threadEpoch;
    const payload = {
      workspaceId: this.workspaceId,
      docId: this.opts.independentMode ? undefined : this.docId,
      promptName: CHAT_PROMPT_KEY,
      reuseLatestChat: false,
      ...(extra.pinned !== undefined ? { pinned: extra.pinned } : {}),
    };
    const created = this.opts.client
      ? await this.opts.client.createSessionWithHistory(payload)
      : await AIProvider.session?.createSessionWithHistory(payload);
    if (!created || this.disposed || this.threadEpoch !== startEpoch) {
      return null;
    }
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
      this.selectionSourceDocId$.value = undefined;
    });
  }

  async openSession(sessionId: string): Promise<void> {
    const seq = this.nextSeq();
    batch(() => {
      this.loadingSession$.value = true;
      this.sessionError$.value = false;
      this.quote$.value = "";
      this.markdown$.value = "";
      this.selectionSourceDocId$.value = undefined;
    });
    try {
      const fetched = await this.fetchSessionById(sessionId);
      if (!this.isLive(seq)) return;
      if (!fetched) throw new Error("Requested conversation unavailable");
      this.applySession(fetched);
    } catch {
      if (!this.isLive(seq)) return;
      batch(() => {
        this.sessionError$.value = true;
        this.loadingSession$.value = false;
      });
    }
  }

  async togglePin(): Promise<void> {
    const active = this.session$.value;
    if (!active) {
      const created = await this.ensureSession({ pinned: true });
      if (created && !this.disposed) {
        this.session$.value = { ...created, pinned: true };
      }
      return;
    }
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
    try {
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
      notif?.toast(
        t["com.myoxus.ai.chat-panel.session.delete.toast.success"](),
      );
      return true;
    } catch {
      notif?.toast(t["com.myoxus.ai.chat-panel.session.delete.toast.failed"]());
      return false;
    }
  }

  async clearActiveHistory(t: I18nInstance): Promise<boolean> {
    const active = this.session$.value;
    if (!active) return false;
    const notif = this.opts.notificationService;
    if (notif) {
      const confirmed = await notif.confirm({
        title: t["com.myoxus.ai.chat-panel.session.delete.confirm.title"](),
        message: t["com.myoxus.ai.chat-panel.session.delete.confirm.message"](),
        confirmText: t["Delete"](),
        cancelText: t["Cancel"](),
      });
      if (!confirmed) return false;
    }
    try {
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
      notif?.toast(
        t["com.myoxus.ai.chat-panel.session.delete.toast.success"](),
      );
      return true;
    } catch {
      notif?.toast(t["com.myoxus.ai.chat-panel.session.delete.toast.failed"]());
      return false;
    }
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
      ...(snap.blobs ?? []).map((b): ChatChip => ({
        sourceId: b.id,
        name: b.id,
        state: b.status ?? "finished",
        createdAt: b.createdAt,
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
        isFileChip(chip) || isAttachmentChip(chip) || isDocChip(chip)
          ? "processing"
          : "finished",
      createdAt: Date.now(),
    };

    if (existing) {
      this.updateChip(existing, activating);
    } else {
      this.chips$.value = [...this.chips$.value, activating];
    }

    if (isDocChip(chip)) {
      try {
        const ctxId = await this.ensureContextId();
        if (!ctxId || !AIProvider.context) {
          this.updateChip(activating, { state: "finished" });
          return;
        }
        const added = await AIProvider.context.addContextDoc({
          contextId: ctxId,
          docId: chip.docId,
        });
        const nextState = added?.status ?? "finished";
        this.updateChip(activating, { state: nextState });
        if (nextState === "processing") {
          this.startContextPolling();
        }
      } catch (err) {
        this.updateChip(activating, {
          state: "failed",
          tooltip: err instanceof Error ? err.message : undefined,
        });
      }
    } else if (isFileChip(chip)) {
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
    } else if (isAttachmentChip(chip)) {
      try {
        const ctxId = await this.ensureContextId();
        if (!ctxId || !AIProvider.context)
          throw new Error("Context unavailable");
        const added = await AIProvider.context.addContextBlob({
          contextId: ctxId,
          blobId: chip.sourceId,
        });
        const nextState = added?.status ?? "finished";
        this.updateChip(activating, { state: nextState });
        if (nextState === "processing") {
          this.startContextPolling();
        }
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

  async retryFileChip(chip: FileChip): Promise<void> {
    this.updateChip(chip, { state: "processing", tooltip: null });
    try {
      const ctxId = await this.ensureContextId();
      if (!ctxId || !AIProvider.context) throw new Error("Context unavailable");
      if (chip.fileId) {
        const retried = await AIProvider.context.retryContextFile({
          contextId: ctxId,
          fileId: chip.fileId,
        });
        this.updateChip(chip, {
          state: retried.status,
          tooltip: retried.error ?? null,
        });
      } else {
        const uploaded = await AIProvider.context.addContextFile(chip.file, {
          contextId: ctxId,
        });
        this.updateChip(chip, {
          fileId: uploaded.id,
          blobId: uploaded.blobId,
          state: uploaded.status,
          tooltip: uploaded.error ?? null,
        });
      }
      this.startContextPolling();
    } catch (err) {
      this.updateChip(chip, {
        state: "failed",
        tooltip: err instanceof Error ? err.message : undefined,
      });
    }
  }

  async retryAttachmentChip(chip: AttachmentChip): Promise<void> {
    this.updateChip(chip, { state: "processing", tooltip: null });
    try {
      const ctxId = await this.ensureContextId();
      if (!ctxId || !AIProvider.context) throw new Error("Context unavailable");
      const added = await AIProvider.context.addContextBlob({
        contextId: ctxId,
        blobId: chip.sourceId,
      });
      const nextState = added?.status ?? "finished";
      this.updateChip(chip, { state: nextState });
      if (nextState === "processing") {
        this.startContextPolling();
      }
    } catch (err) {
      this.updateChip(chip, {
        state: "failed",
        tooltip: err instanceof Error ? err.message : undefined,
      });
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
    } else if (isAttachmentChip(chip)) {
      await AIProvider.context.removeContextBlob({
        contextId: ctxId,
        blobId: chip.sourceId,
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

  setSelectionContext(
    quote: string,
    markdown?: string,
    sourceDocId?: string,
  ): void {
    const normalizedQuote = quote.trim();
    const normalizedMarkdown = (markdown ?? quote).trim();
    batch(() => {
      if (!normalizedQuote && !normalizedMarkdown) {
        this.quote$.value = "";
        this.markdown$.value = "";
        this.selectionSourceDocId$.value = undefined;
      } else {
        this.quote$.value = normalizedQuote || normalizedMarkdown;
        this.markdown$.value = normalizedMarkdown || normalizedQuote;
        this.selectionSourceDocId$.value = sourceDocId ?? this.docId;
      }
    });
  }

  clearSelectionContext(): void {
    batch(() => {
      this.quote$.value = "";
      this.markdown$.value = "";
      this.selectionSourceDocId$.value = undefined;
    });
  }

  setPendingDraft(text: string): void {
    this.pendingDraft$.value = text;
  }

  consumePendingDraft(): string | null {
    const value = this.pendingDraft$.value;
    if (value !== null) this.pendingDraft$.value = null;
    return value;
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
    this.searchPermissionDenied$.value = false;
    void AIProvider.context
      ?.pollEmbeddingStatus(
        this.workspaceId,
        (s: ContextWorkspaceEmbeddingStatus) => {
          if (!ac.signal.aborted && !this.disposed) {
            const semanticAvailable = Boolean(s.available);
            const semanticState: VirgultumPresets.SemanticSearchState =
              semanticAvailable
                ? "available"
                : s.error === "EMBEDDING_UNCONFIGURED"
                  ? "unconfigured"
                  : s.status === "processing"
                    ? "processing"
                    : "unavailable";
            const nativeSearch =
              typeof s.nativeSearchAvailable === "boolean"
                ? s.nativeSearchAvailable
                : null;
            batch(() => {
              this.searchPermissionDenied$.value = false;
              this.semanticSearchState$.value = semanticState;
              if (nativeSearch !== null) {
                this.nativeSearchAvailable$.value = nativeSearch;
              }
              this.retrievalAvailable$.value = Boolean(
                nativeSearch || semanticAvailable,
              );
            });
          }
        },
        ac.signal,
      )
      .catch((error: unknown) => {
        if (ac.signal.aborted || this.disposed) return;
        const friendly =
          error instanceof UserFriendlyError
            ? error
            : UserFriendlyError.fromAny(error);
        if (
          friendly.status === 403 ||
          friendly.name === "ACTION_FORBIDDEN" ||
          friendly.code === "FORBIDDEN"
        ) {
          this.searchPermissionDenied$.value = true;
        }
      });
  }

  // -------------------------------------------------------------------------
  // SSE Streaming, Stop & Retry
  // -------------------------------------------------------------------------

  private collectActiveContexts() {
    const docs: VirgultumPresets.AIDocContextOption[] = [];
    const files: VirgultumPresets.AIFileContextOption[] = [];
    const selectedSnapshots: string[] = [];
    const selectedHtmls: string[] = [];
    const selectedMarkdowns: string[] = [];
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
      } else if (isSelectedContextChip(chip)) {
        if (chip.snapshot) selectedSnapshots.push(chip.snapshot);
        if (chip.html) selectedHtmls.push(chip.html);
        if (chip.combinedElementsMarkdown) {
          selectedMarkdowns.push(chip.combinedElementsMarkdown);
        }
      }
    }
    const inlineMarkdown = this.markdown$.value.trim();
    if (inlineMarkdown) selectedMarkdowns.push(inlineMarkdown);
    const selectedMarkdown = selectedMarkdowns.join("\n\n") || undefined;
    const selectedSnapshot =
      selectedSnapshots.length > 0 ? selectedSnapshots.join("\n") : undefined;
    const html =
      selectedHtmls.length > 0 ? selectedHtmls.join("\n") : undefined;
    const selectedDocIds = docs.map((d) => d.docId);
    return {
      ...(docs.length ? { docs } : {}),
      ...(files.length ? { files } : {}),
      ...(selectedMarkdown ? { selectedMarkdown } : {}),
      ...(selectedSnapshot ? { selectedSnapshot } : {}),
      ...(html ? { html } : {}),
      ...(selectedDocIds.length ? { selectedDocIds } : {}),
    };
  }

  async sendPrompt(
    rawText: string,
    options?: { onAck?: () => void },
  ): Promise<boolean> {
    const text = rawText.trim();
    const initialImages = this.images$.value;
    if (!text && initialImages.length === 0) return false;
    if (initialImages.length > 0 && !this.canSendImages()) return false;
    if (
      this.preparingTurnToken !== null ||
      this.status$.value === "loading" ||
      this.status$.value === "transmitting"
    ) {
      return false;
    }

    const startEpoch = this.threadEpoch;
    const startStreamSeq = this.streamSeq;
    const prepToken = ++this.prepSeq;
    this.preparingTurnToken = prepToken;
    let session: CopilotChatHistoryFragment | null = null;
    try {
      if (this.opts.beforeSend) {
        await this.opts.beforeSend();
        if (
          this.disposed ||
          this.threadEpoch !== startEpoch ||
          this.streamSeq !== startStreamSeq
        ) {
          return false;
        }
      }

      session = await this.ensureSession();
      if (
        !session ||
        this.disposed ||
        this.threadEpoch !== startEpoch ||
        this.streamSeq !== startStreamSeq
      ) {
        return false;
      }
    } catch (err) {
      if (
        !this.disposed &&
        this.threadEpoch === startEpoch &&
        this.streamSeq === startStreamSeq
      ) {
        batch(() => {
          this.error$.value = mapCopilotError(err);
          this.preAckError$.value = true;
          this.status$.value = "error";
        });
      }
      return false;
    } finally {
      if (this.preparingTurnToken === prepToken) {
        this.preparingTurnToken = null;
      }
    }

    const pendingImages = this.images$.value;
    if (!text && pendingImages.length === 0) return false;
    if (pendingImages.length > 0 && !this.canSendImages()) return false;

    const previewUrls = pendingImages.map((file) => URL.createObjectURL(file));
    this.pendingPreviewUrls.push(...previewUrls);

    const requestId = nanoid();
    const tempUserId = nanoid();
    const userMsg: ChatMessage = {
      id: tempUserId,
      role: "user",
      content: text,
      createdAt: new Date().toISOString(),
      ...(previewUrls.length > 0 ? { attachments: previewUrls } : {}),
    };
    const placeholder: ChatMessage = {
      id: nanoid(),
      role: "assistant",
      content: "",
      createdAt: new Date().toISOString(),
      streamObjects: [],
    };
    const contexts = this.collectActiveContexts();
    const previousMessages = this.messages$.value;

    batch(() => {
      this.messages$.value = [...previousMessages, userMsg, placeholder];
      this.error$.value = null;
      this.preAckError$.value = false;
      this.status$.value = "loading";
    });

    let acknowledged = false;
    let rolledBack = false;
    const rollbackUnacknowledged = (markPreAckError: boolean): boolean => {
      if (acknowledged) return false;
      if (rolledBack) return true;
      rolledBack = true;
      this.revokePreviewUrls(previewUrls);
      if (this.disposed) return true;
      batch(() => {
        this.messages$.value = previousMessages;
        this.preAckError$.value = markPreAckError;
      });
      return true;
    };

    const ok = await this.streamResponse({
      sessionId: session.sessionId,
      input: text,
      attachments: pendingImages,
      requestId,
      contexts,
      onMessageCreated: (createdId) => {
        if (rolledBack || this.disposed) return;
        acknowledged = true;
        if (this.pendingPreAckRollback === rollbackUnacknowledged) {
          this.pendingPreAckRollback = null;
        }
        batch(() => {
          this.messages$.value = this.messages$.value.map((msg) =>
            msg.id === tempUserId ? { ...msg, id: createdId } : msg,
          );
          this.images$.value = [];
          this.quote$.value = "";
          this.markdown$.value = "";
          this.selectionSourceDocId$.value = undefined;
          if (this.status$.value === "loading") {
            this.status$.value = "transmitting";
          }
        });
        options?.onAck?.();
      },
      onPreAckRollback: rollbackUnacknowledged,
    });
    return ok && acknowledged;
  }

  async retryLastTurn(_messageId?: string): Promise<void> {
    const session = this.session$.value;
    if (!session || this.preparingTurnToken !== null) return;
    if (
      this.status$.value === "loading" ||
      this.status$.value === "transmitting"
    ) {
      return;
    }

    const startEpoch = this.threadEpoch;
    const startStreamSeq = this.streamSeq;
    const sessionId = session.sessionId;
    const prepToken = ++this.prepSeq;
    this.preparingTurnToken = prepToken;
    let stored: ChatMessage[];
    try {
      const chats = await AIProvider.histories?.chats(
        this.workspaceId,
        this.opts.independentMode ? undefined : this.docId,
        { sessionId },
      );
      if (
        this.disposed ||
        this.threadEpoch !== startEpoch ||
        this.streamSeq !== startStreamSeq ||
        this.session$.value?.sessionId !== sessionId
      ) {
        return;
      }
      stored =
        (chats?.find((c) => c.sessionId === sessionId)?.messages as
          ChatMessage[] | undefined) ?? (this.messages$.value as ChatMessage[]);
    } catch (err) {
      if (
        !this.disposed &&
        this.threadEpoch === startEpoch &&
        this.streamSeq === startStreamSeq
      ) {
        batch(() => {
          this.error$.value = mapCopilotError(err);
          this.status$.value = "error";
        });
      }
      return;
    } finally {
      if (this.preparingTurnToken === prepToken) {
        this.preparingTurnToken = null;
      }
    }

    const target = resolveRetryTarget(this.messages$.value, stored);
    const trimmed =
      this.messages$.value.at(-1)?.role === "assistant"
        ? this.messages$.value.slice(0, -1)
        : this.messages$.value;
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
      this.preAckError$.value = false;
      this.status$.value = "loading";
    });

    await this.streamResponse({
      sessionId,
      input: target.user.content,
      retry: true,
      requestId: nanoid(),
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
    requestId?: string;
    messageId?: string;
    responseId?: string;
    expectedStreamId?: string;
    contexts: ReturnType<ConversationSessionStore["collectActiveContexts"]>;
    onMessageCreated?: (messageId: string) => void;
    onPreAckRollback?: (markPreAckError: boolean) => boolean;
  }): Promise<boolean> {
    this.stopStream();
    const ac = new AbortController();
    this.streamAbort = ac;
    const mySeq = ++this.streamSeq;
    this.pendingPreAckRollback = args.onPreAckRollback ?? null;

    try {
      const chatAction = AIProvider.actions.chat;
      if (!chatAction) throw new Error("Copilot chat action unavailable");
      const activeModelId = this.opts.aiModelService.effectiveModelId;
      const activeModel = this.opts.aiModelService.models?.value?.find(
        (m) => m.id === activeModelId,
      );
      const rawLevel = this.opts.getReasoningLevel?.()?.trim();
      const supportedLevels = resolveModelReasoningLevels(activeModel);
      const reasoningEffort =
        rawLevel && supportedLevels.includes(rawLevel) ? rawLevel : undefined;
      const legacyReasoning =
        !reasoningEffort &&
        supportedLevels.length === 0 &&
        Boolean(activeModel?.reasoningAvailable) &&
        Boolean(this.opts.isReasoningEnabled?.());
      const stream = chatAction({
        workspaceId: this.workspaceId,
        docId: this.opts.independentMode ? undefined : this.docId,
        sessionId: args.sessionId,
        input: args.input,
        attachments: args.attachments,
        stream: true,
        retry: args.retry,
        requestId: args.requestId,
        messageId: args.messageId,
        responseId: args.responseId,
        expectedStreamId: args.expectedStreamId,
        signal: ac.signal,
        isRootSession: Boolean(this.opts.independentMode),
        reasoning: legacyReasoning,
        reasoningEffort,
        toolsConfig: this.opts.aiToolsConfigService.config.value,
        modelId: activeModelId,
        host: this.opts.getHost?.() ?? undefined,
        contexts: args.contexts,
        onMessageCreated: args.onMessageCreated
          ? (messageId) => {
              if (ac.signal.aborted || this.disposed) return;
              args.onMessageCreated?.(messageId);
            }
          : undefined,
        onRetrievalStatus: (available) => {
          if (!this.disposed) this.retrievalAvailable$.value = available;
        },
        onRetrievalDetail: (detail) => {
          if (this.disposed) return;
          batch(() => {
            this.retrievalAvailable$.value = detail.available;
            if (typeof detail.nativeSearchAvailable === "boolean") {
              this.nativeSearchAvailable$.value = detail.nativeSearchAvailable;
            }
            if (detail.semanticState) {
              this.semanticSearchState$.value = detail.semanticState;
            }
            if (typeof detail.toolsSupported === "boolean") {
              this.streamToolsSupported$.value = detail.toolsSupported;
            }
            if (Array.isArray(detail.availableTools)) {
              this.streamAvailableTools$.value = detail.availableTools;
            }
          });
        },
      });

      for await (const chunk of stream) {
        if (ac.signal.aborted || this.disposed) break;
        if (this.status$.value !== "transmitting") {
          this.status$.value = "transmitting";
        }
        this.messages$.value = appendStreamChunk(this.messages$.value, chunk);
      }

      if (!this.disposed) {
        if (ac.signal.aborted) {
          const rolledBack = args.onPreAckRollback?.(false) ?? false;
          if (this.streamSeq === mySeq) {
            if (!rolledBack) {
              this.stripEmptyTrailingAssistant();
            }
            this.status$.value = "idle";
          }
          return false;
        }
        // Release active-stream handles before enabling the next turn so a
        // follow-up prompt started during server reconciliation is not stopped.
        if (this.streamAbort === ac) this.streamAbort = null;
        if (
          args.onPreAckRollback &&
          this.pendingPreAckRollback === args.onPreAckRollback
        ) {
          this.pendingPreAckRollback = null;
        }
        if (this.streamSeq !== mySeq) return false;
        this.status$.value = "success";
        await this.reconcileServerMessages(args.sessionId, mySeq);
      }
      return true;
    } catch (err) {
      if (ac.signal.aborted || this.disposed) {
        const rolledBack = args.onPreAckRollback?.(false) ?? false;
        if (!this.disposed && this.streamSeq === mySeq) {
          if (!rolledBack) {
            this.stripEmptyTrailingAssistant();
          }
          this.status$.value = "idle";
        }
        return false;
      }
      args.onPreAckRollback?.(true);
      if (this.streamSeq === mySeq) {
        batch(() => {
          this.error$.value = mapCopilotError(err);
          this.status$.value = "error";
        });
      }
      return false;
    } finally {
      if (this.streamAbort === ac) this.streamAbort = null;
      if (
        args.onPreAckRollback &&
        this.pendingPreAckRollback === args.onPreAckRollback
      ) {
        this.pendingPreAckRollback = null;
      }
    }
  }

  private async reconcileServerMessages(
    sessionId: string,
    expectedStreamSeq: number,
  ): Promise<void> {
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
        this.streamSeq === expectedStreamSeq &&
        this.session$.value?.sessionId === sessionId
      ) {
        this.session$.value = matched;
        if (matched.messages?.length) {
          this.messages$.value = matched.messages as HistoryMessage[];
          this.revokePendingPreviewUrls();
        }
      }
    } catch {
      // Non-fatal: streamed messages remain visible even if reconciliation fails.
    }
  }

  stopStream(): void {
    const hadActiveStream =
      this.streamAbort !== null || this.pendingPreAckRollback !== null;
    const rollback = this.pendingPreAckRollback;
    this.pendingPreAckRollback = null;
    this.streamAbort?.abort();
    this.streamAbort = null;
    const rolledBack = rollback ? rollback(false) : false;
    if (
      !this.disposed &&
      hadActiveStream &&
      (this.status$.value === "loading" ||
        this.status$.value === "transmitting")
    ) {
      if (!rolledBack) {
        this.stripEmptyTrailingAssistant();
      }
      this.status$.value = "idle";
    }
  }

  private stopPolling(): void {
    this.pollAbort?.abort();
    this.pollAbort = null;
  }

  /** Marks a memoized store active on effect mount (supports React StrictMode remounts). */
  activate(): void {
    this.disposed = false;
  }

  dispose(): void {
    this.disposed = true;
    this.preparingTurnToken = null;
    this.stopStream();
    this.stopPolling();
    this.revokePendingPreviewUrls();
    this.embeddingAbort?.abort();
    this.embeddingAbort = null;
  }
}
