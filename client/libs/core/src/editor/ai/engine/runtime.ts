// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import type { AuthAccountInfo, AuthService } from "@myoxus/core/modules/server";
import type { TemplateDocService } from "@myoxus/core/modules/template-doc";
import { extractPresentationTemplateApplyPayload } from "@myoxus/core/modules/template-doc/services/presentation-template-materializer";
import type { WorkspaceService } from "@myoxus/core/modules/workspace";
import { ContextEmbedStatus } from "@myoxus/graphql";
import { captureException } from "@sentry/react";
import { BehaviorSubject, Subject } from "rxjs";

import { persistAttachmentWithBlobSync } from "../provider/request-attachments";
import {
  parseSlideDeckOutline,
  type PresentationTemplateResolver,
  serializeSlideDeckOutline,
} from "../slides/slide-builder";
import {
  type CopilotClient,
  downloadSavedCopilotFile,
  extractStreamDeltaText,
  StreamEndpoint,
  textToText,
} from "./transport";
import {
  type ActionEventType,
  type AIActionEvent,
  type AIChatParams,
  type AISendParams,
  type AIUserInfo,
  type PromptKey,
  RequestTimeoutError,
  UnauthorizedError,
} from "./types";

const CHAT_TIMEOUT_MS = 300_000;
const WORKFLOW_TIMEOUT_MS = 180_000;
const POLL_MIN_MS = 1_000;
const POLL_MAX_MS = 30_000;
const EMBEDDING_POLL_MS = 10_000;

type DirectActionKey =
  | "summary"
  | "improveWriting"
  | "improveGrammar"
  | "fixSpelling"
  | "createHeadings"
  | "makeLonger"
  | "makeShorter"
  | "checkCodeErrors"
  | "explainCode"
  | "writeArticle"
  | "writeTwitterPost"
  | "writePoem"
  | "writeOutline"
  | "writeBlogPost"
  | "brainstorm"
  | "findActions"
  | "explain"
  | "explainImage"
  | "generateCaption"
  | "continueWriting"
  | "makeItReal"
  | "makeItRealWithText";

const DIRECT_PROMPTS: Record<DirectActionKey, PromptKey> = {
  summary: "Summary",
  improveWriting: "Improve writing for it",
  improveGrammar: "Improve grammar for it",
  fixSpelling: "Fix spelling for it",
  createHeadings: "Create headings",
  makeLonger: "Make it longer",
  makeShorter: "Make it shorter",
  checkCodeErrors: "Check code error",
  explainCode: "Explain this code",
  writeArticle: "Write an article about this",
  writeTwitterPost: "Write a twitter about this",
  writePoem: "Write a poem about this",
  writeOutline: "Write outline",
  writeBlogPost: "Write a blog post about this",
  brainstorm: "Brainstorm ideas about this",
  findActions: "Find action items from it",
  explain: "Explain this",
  explainImage: "Explain this image",
  generateCaption: "Generate a caption",
  continueWriting: "Continue writing",
  makeItReal: "Make it real",
  makeItRealWithText: "Make it real with text",
};

function accountToProfile(account: AuthAccountInfo | null): AIUserInfo | null {
  return account
    ? {
        id: account.id,
        email: account.email ?? "",
        name: account.label,
        avatarUrl: account.avatar ?? "",
      }
    : null;
}

function delayWithAbort(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const finish = () => {
      clearTimeout(id);
      signal?.removeEventListener("abort", finish);
      resolve();
    };
    const id = setTimeout(finish, ms);
    signal?.addEventListener("abort", finish, { once: true });
  });
}

function classifyFailureEvent(err: unknown): ActionEventType {
  if (err instanceof Error && err.name === "AbortError") return "aborted:stop";
  if (err instanceof UnauthorizedError) return "aborted:login-required";
  if (err instanceof RequestTimeoutError) return "aborted:timeout";
  captureException(err);
  return "error";
}

function isIterableStream(v: unknown): v is VirgultumPresets.TextStream {
  return typeof v === "object" && v !== null && Symbol.asyncIterator in v;
}

type ServiceSlotMap = {
  histories: VirgultumPresets.AIHistoryService;
  session: VirgultumPresets.AISessionService;
  context: VirgultumPresets.AIContextService;
  photoEngine: VirgultumPresets.AIPhotoEngineService;
  embedding: VirgultumPresets.AIEmbeddingService;
  forkChat: (
    opts: VirgultumPresets.AIForkChatSessionOptions,
  ) => string | Promise<string>;
  userInfo: () => AIUserInfo | Promise<AIUserInfo | null> | null;
  presentationTemplate: PresentationTemplateResolver | undefined;
};

type ActionImpl<K extends keyof VirgultumPresets.AIActions> = (
  ...args: Parameters<VirgultumPresets.AIActions[K]>
) =>
  | ReturnType<VirgultumPresets.AIActions[K]>
  | Promise<ReturnType<VirgultumPresets.AIActions[K]>>;

interface RuntimeState {
  LAST_ACTION_SESSIONID: string;
  MAX_LOCAL_HISTORY: number;
  readonly slots: {
    actions: Subject<AIActionEvent>;
    requestOpenWithChat: BehaviorSubject<AIChatParams | null>;
    requestSendWithChat: BehaviorSubject<AISendParams | null>;
    requestLogin: Subject<void>;
    userInfo: Subject<AIUserInfo | null>;
    sessionReady: Subject<string>;
    previewPanelOpenChange: Subject<boolean>;
  };
  readonly actions: Partial<VirgultumPresets.AIActions>;
  readonly actionHistory: Array<
    [keyof VirgultumPresets.AIActions, VirgultumPresets.AITextActionOptions]
  >;
  services: Partial<ServiceSlotMap>;
}

const state: RuntimeState = {
  LAST_ACTION_SESSIONID: "",
  MAX_LOCAL_HISTORY: 10,
  slots: {
    actions: new Subject<AIActionEvent>(),
    requestOpenWithChat: new BehaviorSubject<AIChatParams | null>(null),
    requestSendWithChat: new BehaviorSubject<AISendParams | null>(null),
    requestLogin: new Subject<void>(),
    userInfo: new Subject<AIUserInfo | null>(),
    sessionReady: new Subject<string>(),
    previewPanelOpenChange: new Subject<boolean>(),
  },
  actions: {},
  actionHistory: [],
  services: {},
};

function emitLifecycle(
  action: keyof VirgultumPresets.AIActions,
  options: VirgultumPresets.AITextActionOptions,
  event: ActionEventType,
) {
  state.slots.actions.next({ action, options, event });
}

function instrumentAction<K extends keyof VirgultumPresets.AIActions>(
  name: K,
  impl: ActionImpl<K>,
): VirgultumPresets.AIActions[K] {
  const fn = (options: Parameters<VirgultumPresets.AIActions[K]>[0]) => {
    state.actionHistory.push([name, options]);
    if (state.actionHistory.length > state.MAX_LOCAL_HISTORY) {
      state.actionHistory.shift();
    }
    emitLifecycle(name, options, "started");

    if (options.stream) {
      return {
        [Symbol.asyncIterator](): AsyncIterableIterator<string> {
          let cursor: AsyncIterator<string> | null = null;
          let yieldedScalar = false;
          return {
            [Symbol.asyncIterator]() {
              return this;
            },
            async next() {
              try {
                if (!cursor && !yieldedScalar) {
                  const res = await (impl as (o: unknown) => unknown)(options);
                  if (isIterableStream(res)) {
                    cursor = res[Symbol.asyncIterator]();
                  } else {
                    yieldedScalar = true;
                    emitLifecycle(name, options, "finished");
                    return { done: false, value: String(res) };
                  }
                }
                if (yieldedScalar || !cursor) {
                  return { done: true, value: undefined };
                }
                const step = await cursor.next();
                if (step.done) emitLifecycle(name, options, "finished");
                return step;
              } catch (err) {
                emitLifecycle(name, options, classifyFailureEvent(err));
                throw err;
              }
            },
            async return() {
              return cursor?.return
                ? cursor.return()
                : { done: true as const, value: undefined };
            },
          };
        },
      };
    }

    return (async () => {
      try {
        const res = await (impl as (o: unknown) => unknown)(options);
        emitLifecycle(name, options, "finished");
        return res;
      } catch (err) {
        emitLifecycle(name, options, classifyFailureEvent(err));
        throw err;
      }
    })();
  };
  return fn as unknown as VirgultumPresets.AIActions[K];
}

function provideRuntime<K extends keyof ServiceSlotMap>(
  key: K,
  value: ServiceSlotMap[K],
): void;
function provideRuntime<K extends keyof VirgultumPresets.AIActions>(
  key: K,
  value: ActionImpl<K>,
): void;
function provideRuntime(key: string, value: unknown): void {
  if (
    key === "histories" ||
    key === "session" ||
    key === "context" ||
    key === "photoEngine" ||
    key === "embedding" ||
    key === "forkChat" ||
    key === "userInfo" ||
    key === "presentationTemplate"
  ) {
    (state.services as Record<string, unknown>)[key] = value;
  } else {
    (state.actions as Record<string, unknown>)[key] = instrumentAction(
      key as keyof VirgultumPresets.AIActions,
      value as ActionImpl<keyof VirgultumPresets.AIActions>,
    );
  }
}

/**
 * Shared client Copilot runtime facade binding transport-backed services and
 * instrumented AI actions without class-singleton boilerplate.
 */
export const AIProvider = {
  get LAST_ACTION_SESSIONID() {
    return state.LAST_ACTION_SESSIONID;
  },
  set LAST_ACTION_SESSIONID(id: string) {
    state.LAST_ACTION_SESSIONID = id;
  },
  get MAX_LOCAL_HISTORY() {
    return state.MAX_LOCAL_HISTORY;
  },
  set MAX_LOCAL_HISTORY(limit: number) {
    state.MAX_LOCAL_HISTORY = limit;
  },
  slots: state.slots,
  actions: state.actions,
  actionHistory: state.actionHistory,
  get userInfo() {
    return state.services.userInfo ? state.services.userInfo() : null;
  },
  get photoEngine() {
    return state.services.photoEngine;
  },
  get histories() {
    return state.services.histories;
  },
  get session() {
    return state.services.session;
  },
  get context() {
    return state.services.context;
  },
  get embedding() {
    return state.services.embedding;
  },
  get forkChat() {
    return state.services.forkChat;
  },
  get presentationTemplate() {
    return state.services.presentationTemplate;
  },
  provide: provideRuntime,
};

export function reportResponse(event: ActionEventType): void {
  const latest = state.actionHistory.at(-1);
  if (latest) emitLifecycle(latest[0], latest[1], event);
}

/**
 * Wires workspace-scoped CopilotClient, auth session, and dialog host into the
 * shared AIProvider runtime. Returns a disposer for effect teardown.
 */
export function setupAIProvider(
  client: CopilotClient,
  dialogs: GlobalDialogService,
  auth: AuthService,
  workspace: WorkspaceService,
  templateDoc?: TemplateDocService | null,
): () => void {
  const makeAttachmentPersister = (signal?: AbortSignal) => {
    const blobSync = workspace?.workspace?.docCollection?.blobSync;
    if (!blobSync) return undefined;
    return (attachment: Blob | File) =>
      persistAttachmentWithBlobSync(blobSync, attachment, signal);
  };
  const openSession = async (opts: VirgultumPresets.AICreateSessionOptions) => {
    if (opts.sessionId) return opts.sessionId;
    if (opts.retry && state.LAST_ACTION_SESSIONID) {
      return state.LAST_ACTION_SESSIONID;
    }
    const id = await client.createSession({
      workspaceId: opts.workspaceId,
      docId: opts.docId,
      promptName: opts.promptName,
      pinned: opts.pinned,
      reuseLatestChat: opts.reuseLatestChat,
    });
    state.LAST_ACTION_SESSIONID = id;
    state.slots.sessionReady.next(id);
    return id;
  };

  AIProvider.provide("userInfo", () =>
    accountToProfile(auth.session.account$.value),
  );
  AIProvider.provide("photoEngine", {
    searchImages: (opts) => client.searchUnsplashImages(opts),
  });
  AIProvider.provide("embedding", {
    getEmbeddingStatus: (workspaceId) => client.getEmbeddingStatus(workspaceId),
  });
  AIProvider.provide("forkChat", (opts) => client.forkSession(opts));
  const presentationTemplateResolver: PresentationTemplateResolver | undefined =
    templateDoc
      ? async (boundTemplateId) => {
          if (workspace?.workspace?.flavour === "local") {
            return null;
          }
          try {
            const templates = await templateDoc.listPresentationTemplates();
            if (!templates.length) return null;
            const descriptor =
              (boundTemplateId
                ? templates.find(
                    (entry) =>
                      entry.slug === boundTemplateId ||
                      entry.templateId === boundTemplateId,
                  )
                : undefined) ?? templates[0];
            if (!descriptor) return null;
            const rawPayload =
              await templateDoc.fetchPresentationLayoutsPayload(
                descriptor.layoutsUrl,
              );
            const extracted = extractPresentationTemplateApplyPayload(
              rawPayload,
              descriptor,
            );
            const blobSync = workspace?.workspace?.docCollection?.blobSync;
            if (extracted.assets.length > 0 && blobSync) {
              for (const asset of extracted.assets) {
                await blobSync.set(asset.key, asset.blob);
                const uploaded = await Promise.resolve(
                  blobSync.upload(asset.key),
                );
                if (uploaded !== true) {
                  throw new Error(
                    `Failed to upload presentation template asset ${asset.key}`,
                  );
                }
              }
            }
            return extracted;
          } catch {
            return null;
          }
        }
      : undefined;
  AIProvider.provide("presentationTemplate", presentationTemplateResolver);

  AIProvider.provide("histories", {
    chats: (ws, doc, opts) => client.getSessions(ws, {}, doc, opts),
    actions: (ws, doc, opts) => client.getHistories(ws, doc, opts),
    ids: (ws, doc, opts) => client.getHistoryIds(ws, doc, opts),
    cleanup: async (workspaceId, docId, sessionIds) => {
      await client.cleanupSessions({ workspaceId, docId, sessionIds });
    },
  });

  AIProvider.provide("session", {
    createSession: (opts) => client.createSession(opts),
    createSessionWithHistory: (opts) => client.createSessionWithHistory(opts),
    updateSession: (opts) => client.updateSession(opts),
    getSession: (ws, sid) => client.getSession(ws, sid),
    getSessions: (ws, doc, opts) => client.getSessions(ws, {}, doc, opts),
    getRecentSessions: (ws, limit, offset) =>
      client.getRecentSessions(ws, limit, offset),
    exportMessage: (msgId, fmt) => client.exportMessage(msgId, fmt),
    downloadGeneratedFile: (file, isCurrent) =>
      downloadSavedCopilotFile(
        client.fetchFile ?? ((u) => fetch(u, { credentials: "include" })),
        file,
        isCurrent,
      ),
  });

  AIProvider.provide("context", {
    createContext: client.createContext,
    getContextId: async (ws, sid) => (await client.listContext(ws, sid))[0]?.id,
    getContextDocsAndFiles: (ws, sid, ctxId) =>
      client.listContextObject(ws, sid, ctxId),
    listContext: client.listContext,
    listContextObject: client.listContextObject,
    addContextDoc: client.addContextDoc,
    removeContextDoc: client.removeContextDoc,
    addContextBlob: client.addContextBlob,
    removeContextBlob: client.removeContextBlob,
    addContextFile: client.addContextFile,
    removeContextFile: client.removeContextFile,
    retryContextFile: client.retryContextFile,
    addContextTag: ({ contextId, tagId, docIds }) =>
      client.addContextCategory({
        contextId,
        type: "Tag",
        categoryId: tagId,
        docs: docIds,
      }),
    removeContextTag: ({ contextId, tagId }) =>
      client.removeContextCategory({
        contextId,
        type: "Tag",
        categoryId: tagId,
      }),
    addContextCollection: ({ contextId, collectionId, docIds }) =>
      client.addContextCategory({
        contextId,
        type: "Collection",
        categoryId: collectionId,
        docs: docIds,
      }),
    removeContextCollection: ({ contextId, collectionId }) =>
      client.removeContextCategory({
        contextId,
        type: "Collection",
        categoryId: collectionId,
      }),
    matchContext: client.matchContext,
    applyDocUpdates: client.applyDocUpdates,
    pollContextDocsAndFiles: async (ws, sid, ctxId, onPoll, signal) => {
      let waitMs = POLL_MIN_MS;
      while (!signal?.aborted) {
        const snap = await client.listContextObject(ws, sid, ctxId);
        onPoll(snap);
        const busy =
          snap.docs.some((d) => d.status === ContextEmbedStatus.processing) ||
          snap.files.some((f) => f.status === ContextEmbedStatus.processing) ||
          snap.blobs.some((b) => b.status === ContextEmbedStatus.processing);
        if (!busy) return;
        await delayWithAbort(waitMs, signal);
        waitMs = Math.min(waitMs * 2, POLL_MAX_MS);
      }
    },
    pollEmbeddingStatus: async (ws, onPoll, signal) => {
      while (!signal?.aborted) {
        const s = await client.getEmbeddingStatus(ws);
        if (signal?.aborted) return;
        if (s) {
          onPoll(s);
          // Finished/failed are terminal, including an unconfigured endpoint.
          // Do not leave a workspace-wide timer running after a known outcome.
          if (s.status !== "processing") return;
        }
        await delayWithAbort(EMBEDDING_POLL_MS, signal);
      }
    },
  });

  for (const [key, promptName] of Object.entries(DIRECT_PROMPTS) as Array<
    [DirectActionKey, PromptKey]
  >) {
    AIProvider.provide(key, (opts) =>
      textToText({
        client,
        sessionId: openSession({
          workspaceId: opts.workspaceId,
          docId: opts.docId,
          promptName,
          retry: opts.retry,
        }),
        content: opts.input,
        attachments: opts.attachments,
        host: opts.host,
        persistAttachment: makeAttachmentPersister(opts.signal),
        stream: opts.stream,
        retry: opts.retry,
        requestId: opts.requestId,
        messageId: opts.messageId,
        signal: opts.signal,
        onMessageCreated: opts.onMessageCreated,
      }),
    );
  }

  AIProvider.provide("translate", (opts) =>
    textToText({
      client,
      sessionId: openSession({
        workspaceId: opts.workspaceId,
        docId: opts.docId,
        promptName: "Translate to",
        retry: opts.retry,
      }),
      content: opts.input,
      params: { language: opts.lang },
      stream: opts.stream,
      retry: opts.retry,
      signal: opts.signal,
      host: opts.host,
    }),
  );

  AIProvider.provide("changeTone", (opts) =>
    textToText({
      client,
      sessionId: openSession({
        workspaceId: opts.workspaceId,
        docId: opts.docId,
        promptName: "Change tone to",
        retry: opts.retry,
      }),
      content: opts.input,
      params: { tone: opts.tone.toLowerCase() },
      stream: opts.stream,
      retry: opts.retry,
      signal: opts.signal,
      host: opts.host,
    }),
  );

  AIProvider.provide("chat", (opts) =>
    textToText({
      client,
      sessionId: openSession({
        workspaceId: opts.workspaceId,
        docId: opts.docId,
        promptName: "Chat With Myoxus AI",
        sessionId: opts.sessionId,
        retry: opts.retry,
        pinned: opts.isRootSession ? false : undefined,
      }),
      content: opts.input,
      attachments: opts.attachments,
      host: opts.host,
      persistAttachment: makeAttachmentPersister(opts.signal),
      params: {
        ...opts.params,
        ...(opts.contexts?.docs !== undefined
          ? { docs: opts.contexts.docs }
          : {}),
        ...(opts.contexts?.files !== undefined
          ? { files: opts.contexts.files }
          : {}),
        ...(opts.contexts?.selectedSnapshot !== undefined
          ? { selectedSnapshot: opts.contexts.selectedSnapshot }
          : {}),
        ...(opts.contexts?.selectedMarkdown !== undefined
          ? { selectedMarkdown: opts.contexts.selectedMarkdown }
          : {}),
        ...(opts.contexts?.html !== undefined
          ? { html: opts.contexts.html }
          : {}),
        ...(opts.docId ? { currentDocId: opts.docId } : {}),
      },
      stream: opts.stream,
      retry: opts.retry,
      reasoning: opts.reasoning,
      reasoningEffort: opts.reasoningEffort,
      modelId: opts.modelId,
      toolsConfig: opts.toolsConfig,
      requestId: opts.requestId,
      messageId: opts.messageId,
      responseId: opts.responseId,
      expectedStreamId: opts.expectedStreamId,
      timeout: CHAT_TIMEOUT_MS,
      streamTimeout: null,
      signal: opts.signal,
      endpoint: StreamEndpoint.StreamObject,
      onMessageCreated: opts.onMessageCreated,
      onRetrievalStatus: opts.onRetrievalStatus,
      onRetrievalDetail: opts.onRetrievalDetail,
    }),
  );

  AIProvider.provide("brainstormMindmap", (opts) =>
    textToText({
      client,
      sessionId: openSession({
        workspaceId: opts.workspaceId,
        docId: opts.docId,
        promptName: "workflow:brainstorm",
        retry: opts.retry,
      }),
      content: opts.input,
      attachments: opts.attachments,
      host: opts.host,
      params: opts.regenerate ? { regenerate: true } : undefined,
      stream: opts.stream,
      retry: opts.retry,
      timeout: WORKFLOW_TIMEOUT_MS,
      signal: opts.signal,
      endpoint: StreamEndpoint.Workflow,
    }),
  );

  AIProvider.provide("expandMindmap", (opts) =>
    textToText({
      client,
      sessionId: openSession({
        workspaceId: opts.workspaceId,
        docId: opts.docId,
        promptName: "Expand mind map",
        retry: opts.retry,
      }),
      content: opts.content,
      params: { mindmap: opts.mindmap },
      stream: opts.stream,
      retry: opts.retry,
      signal: opts.signal,
      host: opts.host,
    }),
  );

  AIProvider.provide("createSlides", (opts) => {
    const output = textToText({
      client,
      sessionId: openSession({
        workspaceId: opts.workspaceId,
        docId: opts.docId,
        promptName: "workflow:presentation",
        retry: opts.retry,
      }),
      content: opts.input,
      attachments: opts.attachments,
      persistAttachment: makeAttachmentPersister(opts.signal),
      params: { contents: opts.contents, images: opts.images },
      stream: opts.stream,
      retry: opts.retry,
      timeout: WORKFLOW_TIMEOUT_MS,
      signal: opts.signal,
      endpoint: StreamEndpoint.Workflow,
      host: opts.host,
    });
    if (!opts.stream) {
      return Promise.resolve(output as Promise<string>).then((raw) => {
        const text = extractStreamDeltaText(raw);
        const slides = parseSlideDeckOutline(text);
        return slides.length > 0 ? serializeSlideDeckOutline(slides) : "";
      });
    }
    const streamSource = output as VirgultumPresets.TextStream;
    return {
      async *[Symbol.asyncIterator]() {
        let rawBuffer = "";
        let lastSnapshot = "";
        for await (const chunk of streamSource) {
          const delta = extractStreamDeltaText(chunk);
          if (!delta) continue;
          rawBuffer += delta;
          const slides = parseSlideDeckOutline(rawBuffer);
          if (slides.length > 0) {
            const snapshot = serializeSlideDeckOutline(slides);
            if (snapshot !== lastSnapshot) {
              lastSnapshot = snapshot;
              yield snapshot;
            }
          }
        }
        const finalSlides = parseSlideDeckOutline(rawBuffer);
        if (finalSlides.length > 0) {
          const finalSnapshot = serializeSlideDeckOutline(finalSlides);
          if (finalSnapshot !== lastSnapshot) {
            yield finalSnapshot;
          }
        }
      },
    };
  });

  const subs = [
    auth.session.account$.subscribe((account) => {
      state.slots.userInfo.next(accountToProfile(account));
    }),
    state.slots.requestLogin.subscribe(() => {
      dialogs.open("sign-in", {});
    }),
  ];

  return () => {
    if (state.services.presentationTemplate === presentationTemplateResolver) {
      state.services.presentationTemplate = undefined;
    }
    for (const sub of subs) sub.unsubscribe();
  };
}
