// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { ContextEmbedStatus } from "@myoxus/graphql";
import { type I18nInstance, SUPPORTED_LANGUAGES } from "@myoxus/i18n";
import { signal } from "@preact/signals-core";
import { EdgelessFrameManagerIdentifier } from "@virgultum/editor/blocks/frame";
import type { EditorHost } from "@virgultum/editor/std";
import { TextSelection } from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { isValidElement } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { ConversationSessionStore } from "../conversation/conversation-store";
import type { DocDisplayConfig } from "../conversation/types";
import { CopilotTool } from "../tool/copilot-tool";
import { filterAIItemGroup } from "../widgets/ai-panel/utils";
import {
  buildActionGroupsForScope,
  COPILOT_ACTION_CATALOG,
} from "./action-catalog";
import {
  buildPanelConfigForAction,
  extractStreamDeltaText,
} from "./action-runner";
import {
  ADD_TO_EDGELESS_AS_NOTE,
  collectEditorSelection,
  CREATE_AS_LINKED_DOC,
  EDGELESS_INSERT,
  PAGE_INSERT,
  renderSlidesPreview,
  SAVE_AS_BLOCK,
  SAVE_AS_DOC,
} from "./editor-context";
import { AIProvider, setupAIProvider } from "./runtime";
import { CopilotClient } from "./transport";
import {
  buildSlideTemplate,
  parseSlideDeckOutline,
} from "../slides/slide-builder";

function makeStubI18n(): I18nInstance {
  return new Proxy(
    {},
    {
      get: (_target, prop) => () => String(prop),
    },
  ) as unknown as I18nInstance;
}

function makeStubDocDisplayConfig(): DocDisplayConfig {
  return {
    getIcon: () => null as never,
    getTitle: (id: string) => `Doc ${id}`,
    getTitleSignal: () => ({ signal: signal(""), cleanup: () => {} }),
    getDocMeta: () => null,
    getDocPrimaryMode: () => "page",
    getDoc: () => null,
    getReferenceDocs: () => ({ signal: signal([]), cleanup: () => {} }),
    getTags: () => ({ signal: signal([]), cleanup: () => {} }),
    getTagTitle: (id: string) => id,
    getTagPageIds: () => [],
    getCollections: () => ({ signal: signal([]), cleanup: () => {} }),
    getCollectionPageIds: () => [],
  };
}

describe("FIX-B6 AI parity contracts", () => {
  const disposers: Array<() => void> = [];

  afterEach(() => {
    while (disposers.length > 0) {
      disposers.pop()?.();
    }
    AIProvider.slots.requestOpenWithChat.next(null);
    AIProvider.slots.requestSendWithChat.next(null);
    vi.restoreAllMocks();
  });

  test("setupAIProvider emits top-level RAG payload keys, persists attachments, and lowercases changeTone", async () => {
    const createMessage = vi.fn(async () => "msg-1");
    const createSession = vi.fn(async () => "sess-1");
    const fetchTextStream = vi.fn(
      async () =>
        new Response("event: done\ndata: {}\n\n", {
          status: 200,
          headers: { "content-type": "text/event-stream" },
        }),
    );
    const blobSet = vi.fn(async () => "blob-uploaded-1");
    const blobUpload = vi.fn(async () => true);

    const client = {
      createMessage,
      createSession,
      fetchTextStream,
      fetchFile: vi.fn(),
      getEmbeddingStatus: vi.fn(),
      searchUnsplashImages: vi.fn(),
      forkSession: vi.fn(),
      getSessions: vi.fn(),
      getHistories: vi.fn(),
      getHistoryIds: vi.fn(),
      cleanupSessions: vi.fn(),
      createSessionWithHistory: vi.fn(),
      updateSession: vi.fn(),
      getSession: vi.fn(),
      getRecentSessions: vi.fn(),
      exportMessage: vi.fn(),
      createContext: vi.fn(),
      listContext: vi.fn(),
      listContextObject: vi.fn(),
      addContextDoc: vi.fn(),
      removeContextDoc: vi.fn(),
      addContextBlob: vi.fn(),
      removeContextBlob: vi.fn(),
      addContextFile: vi.fn(),
      removeContextFile: vi.fn(),
      retryContextFile: vi.fn(),
      addContextCategory: vi.fn(),
      removeContextCategory: vi.fn(),
      matchContext: vi.fn(),
      applyDocUpdates: vi.fn(),
    } as unknown as CopilotClient;

    const dispose = setupAIProvider(
      client,
      { open: vi.fn() } as never,
      {
        session: {
          account$: {
            value: null,
            subscribe: () => ({ unsubscribe: () => {} }),
          },
        },
      } as never,
      {
        workspace: {
          docCollection: {
            blobSync: { set: blobSet, upload: blobUpload },
          },
        },
      } as never,
    );
    disposers.push(dispose);

    const file = new File(["img"], "shot.png", { type: "image/png" });
    await AIProvider.actions.chat!({
      workspaceId: "ws-1",
      docId: "doc-current",
      sessionId: "sess-1",
      input: "Find the fact",
      attachments: [file],
      contexts: {
        docs: [
          {
            docId: "doc-ref",
            docTitle: "Ref",
            docContent: "",
            tags: "",
            createDate: "",
            updatedDate: "",
          },
        ],
        files: [
          {
            blobId: "blob-1",
            fileName: "notes.txt",
            fileType: "text/plain",
            fileContent: "",
          },
        ],
        selectedMarkdown: "QUOTE_FACT",
        selectedSnapshot: { text: "SNAP_FACT" },
        html: "<p>HTML_FACT</p>",
      },
    });

    expect(blobSet).toHaveBeenCalledWith(file);
    expect(blobUpload).toHaveBeenCalledWith("blob-uploaded-1");
    expect(createMessage).toHaveBeenCalledTimes(1);
    const [messagePayload] = (createMessage.mock.calls[0] ?? []) as unknown as [
      {
        attachments?: string[];
        params?: Record<string, unknown>;
      },
    ];
    expect(messagePayload.attachments).toEqual(["blob-uploaded-1"]);
    expect(messagePayload.params).toMatchObject({
      docs: [expect.objectContaining({ docId: "doc-ref" })],
      files: [expect.objectContaining({ blobId: "blob-1" })],
      currentDocId: "doc-current",
      selectedMarkdown: "QUOTE_FACT",
      selectedSnapshot: { text: "SNAP_FACT" },
      html: "<p>HTML_FACT</p>",
    });
    expect(messagePayload.params).not.toHaveProperty("contexts");

    await AIProvider.actions.changeTone!({
      workspaceId: "ws-1",
      docId: "doc-current",
      input: "Hello",
      tone: "Professional",
    });
    const [tonePayload] = (createMessage.mock.calls[1] ?? []) as unknown as [
      { params?: Record<string, unknown> },
    ];
    expect(tonePayload.params).toEqual({ tone: "professional" });
  });

  test("extractStreamDeltaText parses StreamObject delta frames and ignores non-text frames", () => {
    expect(
      extractStreamDeltaText(
        JSON.stringify({ type: "text-delta", textDelta: "Hello " }),
      ),
    ).toBe("Hello ");
    expect(
      extractStreamDeltaText(
        JSON.stringify({ type: "reasoning", textDelta: "secret thought" }),
      ),
    ).toBe("");
    expect(
      extractStreamDeltaText(
        JSON.stringify({
          type: "tool-call",
          toolCallId: "tc-1",
          toolName: "doc_compose",
          args: {},
        }),
      ),
    ).toBe("");
    expect(extractStreamDeltaText("Plain text chunk")).toBe("Plain text chunk");
  });

  test("pollEmbeddingStatus terminates immediately on failed or finished status", async () => {
    const getEmbeddingStatus = vi.fn(async () => ({
      total: 10,
      embedded: 0,
      status: "failed",
      available: false,
    }));
    const client = {
      getEmbeddingStatus,
    } as unknown as CopilotClient;

    const dispose = setupAIProvider(
      client,
      { open: vi.fn() } as never,
      {
        session: {
          account$: {
            value: null,
            subscribe: () => ({ unsubscribe: () => {} }),
          },
        },
      } as never,
      { workspace: { docCollection: {} } } as never,
    );
    disposers.push(dispose);

    const onPoll = vi.fn();
    await AIProvider.context!.pollEmbeddingStatus("ws-1", onPoll);
    expect(getEmbeddingStatus).toHaveBeenCalledTimes(1);
    expect(onPoll).toHaveBeenCalledTimes(1);
  });

  test("searchUnsplashImages parses data.results[].urls.regular with crop parameters", async () => {
    const mockFetch = vi.fn(
      async () =>
        new Response(
          JSON.stringify({
            results: [
              { urls: { regular: "https://images.unsplash.com/photo-1" } },
              { urls: { regular: "https://images.unsplash.com/photo-2" } },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    );
    const client = new CopilotClient(
      vi.fn() as never,
      undefined,
      mockFetch as never,
    );
    const urls = await client.searchUnsplashImages({
      query: "forest",
      width: 800,
      height: 600,
    });
    expect(urls).toHaveLength(2);
    expect(urls[0]).toContain("https://images.unsplash.com/photo-1");
    expect(urls[0]).toContain("fit=crop");
    expect(urls[0]).toContain("w=800");
    expect(urls[0]).toContain("h=600");
  });

  test("ChatAction icons are real React SVG elements and mutating actions enforce readonly guard", () => {
    const actions = [
      PAGE_INSERT,
      EDGELESS_INSERT,
      ADD_TO_EDGELESS_AS_NOTE,
      SAVE_AS_DOC,
      SAVE_AS_BLOCK,
      CREATE_AS_LINKED_DOC,
    ];
    for (const action of actions) {
      expect(isValidElement(action.icon)).toBe(true);
      expect(typeof action.icon).not.toBe("string");
    }

    const readonlyHost = {
      std: { store: { readonly$: { value: true } } },
    } as unknown as EditorHost;
    const writableHost = {
      std: { store: { readonly$: { value: false } } },
    } as unknown as EditorHost;

    expect(PAGE_INSERT.showWhen(readonlyHost)).toBe(false);
    expect(EDGELESS_INSERT.showWhen(readonlyHost)).toBe(false);
    expect(ADD_TO_EDGELESS_AS_NOTE.showWhen(readonlyHost)).toBe(false);
    expect(SAVE_AS_BLOCK.showWhen(readonlyHost)).toBe(false);
    expect(CREATE_AS_LINKED_DOC.showWhen(readonlyHost)).toBe(false);
    expect(SAVE_AS_DOC.showWhen(readonlyHost)).toBe(true);

    expect(PAGE_INSERT.showWhen(writableHost)).toBe(true);
    expect(ADD_TO_EDGELESS_AS_NOTE.showWhen(writableHost)).toBe(true);
    expect(SAVE_AS_BLOCK.showWhen(writableHost)).toBe(true);
  });

  test("collectEditorSelection includes all middle blocks when 3+ blocks are selected", async () => {
    const b1 = {
      id: "b1",
      flavour: "myoxus:paragraph",
      text: { toString: () => "Hello first" },
      children: [],
    };
    const b2 = {
      id: "b2",
      flavour: "myoxus:paragraph",
      text: { toString: () => "Middle second" },
      children: [],
    };
    const b3 = {
      id: "b3",
      flavour: "myoxus:paragraph",
      text: { toString: () => "Middle third" },
      children: [],
    };
    const b4 = {
      id: "b4",
      flavour: "myoxus:paragraph",
      text: { toString: () => "Final fourth" },
      children: [],
    };
    const note = {
      id: "note",
      flavour: "myoxus:note",
      children: [b1, b2, b3, b4],
    };
    const root = { id: "root", flavour: "myoxus:page", children: [note] };
    const byId = new Map([root, note, b1, b2, b3, b4].map((b) => [b.id, b]));

    const textSel = new TextSelection({
      from: { blockId: "b1", index: 6, length: 5 },
      to: { blockId: "b4", index: 0, length: 5 },
    });

    const host = {
      selection: {
        find: (ctor: unknown) => (ctor === TextSelection ? textSel : null),
        filter: () => [],
      },
      store: {
        root,
        getModelById: (id: string) => byId.get(id) ?? null,
      },
      std: { getOptional: () => null },
    } as unknown as EditorHost;

    const result = await collectEditorSelection(host);
    expect(result.models.map((m) => m.id)).toEqual(["b1", "b2", "b3", "b4"]);
    expect(result.markdown).toBe(
      "first\n\nMiddle second\n\nMiddle third\n\nFinal",
    );
  });

  test("COPILOT_ACTION_CATALOG includes all 8 restored actions and image/mindmap when guards", () => {
    const ids = new Set(COPILOT_ACTION_CATALOG.map((s) => s.id));
    for (const required of [
      "improve-grammar",
      "create-headings",
      "write-twitter-post",
      "write-poem",
      "write-blog-post",
      "brainstorm",
      "expand-mindmap",
      "regenerate-mindmap",
    ]) {
      expect(ids.has(required)).toBe(true);
    }

    const explainImage = COPILOT_ACTION_CATALOG.find(
      (s) => s.id === "explain-image",
    )!;
    const genCaption = COPILOT_ACTION_CATALOG.find(
      (s) => s.id === "generate-caption",
    )!;
    const emptyHost = {
      selection: { filter: () => [] },
      store: { getModelById: () => null },
      std: { getOptional: () => null },
    } as unknown as EditorHost;
    expect(explainImage.when?.(emptyHost)).toBe(false);
    expect(genCaption.when?.(emptyHost)).toBe(false);
  });

  test("ConversationSessionStore runs beforeSend (fork-before-send), persists chips, confirms clear, preserves draft until ack, and hydrates doc sessions with action/fork filters", async () => {
    const order: string[] = [];
    const confirm = vi.fn(async () => false);
    const toast = vi.fn();
    const cleanupSessions = vi.fn(async () => {});
    const addContextDoc = vi.fn(async () => ({
      id: "doc-1",
      status: ContextEmbedStatus.finished,
      createdAt: 1,
    }));
    const addContextBlob = vi.fn(async () => ({
      id: "blob-1",
      status: ContextEmbedStatus.finished,
      createdAt: 1,
    }));
    const getSessions = vi.fn(async () => []);
    const createSessionWithHistory = vi.fn(
      async (opts: { pinned?: boolean }) => {
        order.push("createSession");
        return {
          sessionId: "sess-new",
          workspaceId: "ws-1",
          docId: "doc-1",
          pinned: Boolean(opts.pinned),
          messages: [],
        };
      },
    );

    const prevChat = AIProvider.actions.chat;
    const prevCtx = AIProvider.context;
    const prevSession = AIProvider.session;

    let releaseMessageAck!: (id: string) => void;
    const ackGate = new Promise<string>((resolve) => {
      releaseMessageAck = resolve;
    });

    AIProvider.provide("context", {
      getContextId: vi.fn(async () => "ctx-1"),
      createContext: vi.fn(async () => "ctx-1"),
      addContextDoc,
      addContextBlob,
      removeContextDoc: vi.fn(async () => true),
      removeContextBlob: vi.fn(async () => true),
      listContext: vi.fn(async () => []),
      listContextObject: vi.fn(async () => ({
        docs: [],
        files: [],
        blobs: [],
        tags: [],
        collections: [],
      })),
      getContextDocsAndFiles: vi.fn(async () => ({
        docs: [],
        files: [],
        blobs: [],
        tags: [],
        collections: [],
      })),
      addContextFile: vi.fn(),
      removeContextFile: vi.fn(),
      retryContextFile: vi.fn(),
      addContextTag: vi.fn(),
      removeContextTag: vi.fn(),
      addContextCollection: vi.fn(),
      removeContextCollection: vi.fn(),
      matchContext: vi.fn(),
      applyDocUpdates: vi.fn(),
      pollContextDocsAndFiles: vi.fn(async () => {}),
      pollEmbeddingStatus: vi.fn(async () => {}),
    } as never);

    AIProvider.provide("session", {
      getSessions,
      getSession: vi.fn(async () => null),
      createSessionWithHistory,
      updateSession: vi.fn(async () => "sess-new"),
      createSession: vi.fn(),
      getRecentSessions: vi.fn(),
      exportMessage: vi.fn(),
      downloadGeneratedFile: vi.fn(),
    } as never);

    AIProvider.provide("chat", (opts) => {
      order.push("chat");
      return {
        async *[Symbol.asyncIterator]() {
          const id = await ackGate;
          await opts.onMessageCreated?.(id);
          yield JSON.stringify({ type: "text-delta", textDelta: "Reply!" });
        },
      };
    });

    disposers.push(() => {
      if (prevChat) AIProvider.actions.chat = prevChat;
      if (prevCtx) AIProvider.provide("context", prevCtx);
      if (prevSession) AIProvider.provide("session", prevSession);
    });

    const store = new ConversationSessionStore({
      workspaceId: "ws-1",
      docId: "doc-1",
      independentMode: false,
      client: {
        getSessions,
        getSession: vi.fn(async () => null),
        createSessionWithHistory,
        updateSession: vi.fn(async () => "sess-new"),
        cleanupSessions,
      } as unknown as CopilotClient,
      docDisplayConfig: makeStubDocDisplayConfig(),
      aiToolsConfigService: { config: { value: {} } } as never,
      aiModelService: { effectiveModelId: "model-1" } as never,
      notificationService: {
        confirm,
        toast,
        notify: vi.fn(),
        prompt: vi.fn(),
        notifyMarkdownImportDiagnostics: vi.fn(),
        notifyWithUndoAction: vi.fn(),
      },
      beforeSend: async () => {
        order.push("beforeSend");
      },
    });
    disposers.push(() => store.dispose());

    // 1. Hydrate queries pinned first, then doc sessions with { action: false, fork: false, limit: 1 }.
    await store.hydrate(null);
    expect(getSessions).toHaveBeenCalledWith("ws-1", {}, undefined, {
      pinned: true,
      limit: 1,
    });
    expect(getSessions).toHaveBeenCalledWith("ws-1", {}, "doc-1", {
      action: false,
      fork: false,
      limit: 1,
    });

    // 2. addChip persists DocChip via addContextDoc and AttachmentChip via addContextBlob.
    await store.addChip({ docId: "doc-1", state: "candidate" });
    expect(addContextDoc).toHaveBeenCalledWith({
      contextId: "ctx-1",
      docId: "doc-1",
    });
    await store.addChip({
      sourceId: "blob-1",
      name: "attach.pdf",
      state: "processing",
    });
    expect(addContextBlob).toHaveBeenCalledWith({
      contextId: "ctx-1",
      blobId: "blob-1",
    });
    const attChip = store.chips$.value.find(
      (c) => "sourceId" in c && c.sourceId === "blob-1",
    );
    expect(attChip?.state).toBe(ContextEmbedStatus.finished);

    // 3. sendPrompt runs beforeSend BEFORE ensureSession/chat, and preserves quote/draft until server ack.
    order.length = 0;
    store.session$.value = null;
    store.setSelectionContext("selected quote", "selected quote");
    const onAck = vi.fn();
    const sendPromise = store.sendPrompt("Hello AI", { onAck });
    await vi.waitFor(() => expect(order).toContain("chat"));
    expect(order).toEqual(["beforeSend", "createSession", "chat"]);
    // Before server ack, quote and draft are NOT cleared!
    expect(store.quote$.value).toBe("selected quote");
    expect(onAck).not.toHaveBeenCalled();

    releaseMessageAck("srv-msg-1");
    await sendPromise;
    expect(onAck).toHaveBeenCalledTimes(1);
    expect(store.quote$.value).toBe("");

    // 4. clearActiveHistory prompts for confirmation and aborts when cancelled.
    const t = makeStubI18n();
    expect(await store.clearActiveHistory(t)).toBe(false);
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(cleanupSessions).not.toHaveBeenCalled();

    confirm.mockResolvedValueOnce(true);
    expect(await store.clearActiveHistory(t)).toBe(true);
    expect(cleanupSessions).toHaveBeenCalledTimes(1);
    expect(toast).toHaveBeenCalledWith(
      "com.myoxus.ai.chat-panel.session.delete.toast.success",
    );

    // 5. togglePin on empty session lazily creates a pinned session.
    expect(store.session$.peek()).toBeNull();
    await store.togglePin();
    expect(store.session$.peek()?.pinned).toBe(true);
  });

  test("requestOpenWithChat clears immediately after first subscriber consumes it", () => {
    const receivedFirst: string[] = [];
    const receivedSecond: string[] = [];
    AIProvider.slots.requestOpenWithChat.next({
      docId: "doc-1",
      input: "Follow up on answer",
      fromAnswer: true,
    });

    const sub1 = AIProvider.slots.requestOpenWithChat.subscribe((req) => {
      if (!req) return;
      AIProvider.slots.requestOpenWithChat.next(null);
      receivedFirst.push(req.input ?? "");
    });
    const sub2 = AIProvider.slots.requestOpenWithChat.subscribe((req) => {
      if (!req) return;
      receivedSecond.push(req.input ?? "");
    });
    sub1.unsubscribe();
    sub2.unsubscribe();

    expect(receivedFirst).toEqual(["Follow up on answer"]);
    expect(receivedSecond).toEqual([]);
    expect(AIProvider.slots.requestOpenWithChat.value).toBeNull();
  });

  test("buildActionGroupsForScope localizes all groups, actions, tones and languages in German", async () => {
    const deResModule =
      typeof SUPPORTED_LANGUAGES.de.resource === "function"
        ? (await SUPPORTED_LANGUAGES.de.resource()).default
        : SUPPORTED_LANGUAGES.de.resource;
    const deI18n = new Proxy(
      {},
      {
        get: (_target, prop) => () =>
          (deResModule as Record<string, string>)[String(prop)] ?? String(prop),
      },
    ) as unknown as I18nInstance;

    const canvasGroups = buildActionGroupsForScope("canvas", null, deI18n);
    expect(canvasGroups.map((g) => g.name)).toEqual([
      "Prüfen & erklären",
      "Text bearbeiten",
      "Erstellen",
      "Chat",
    ]);

    const editGroup = canvasGroups.find((g) => g.testId === "ai-group-edit")!;
    const editTextItem = editGroup.items.find(
      (i) => i.testId === "action-edit-text",
    );
    expect(editTextItem?.name).toBe("Überarbeiten & korrigieren");
    expect(editTextItem?.subItem?.map((s) => s.type)).toEqual([
      "Formulierung verbessern",
      "Grammatik korrigieren",
      "Rechtschreibung korrigieren",
      "Ausführlicher formulieren",
      "Kürzen",
    ]);

    const translateItem = editGroup.items.find(
      (i) => i.testId === "action-translate",
    )!;
    expect(translateItem.name).toBe("Übersetzen in");
    expect(translateItem.subItem?.map((s) => s.type)).toContain("Deutsch");
    expect(translateItem.subItem?.map((s) => s.type)).toContain("Französisch");
    expect(translateItem.subItem?.map((s) => s.type)).not.toContain("German");

    const toneItem = editGroup.items.find(
      (i) => i.testId === "action-change-tone",
    )!;
    expect(toneItem.name).toBe("Tonfall ändern");
    expect(toneItem.subItem?.map((s) => s.type)).toEqual([
      "Professionell",
      "Locker",
      "Freundlich",
      "Kritisch",
      "Humorvoll",
    ]);

    const chatGroup = canvasGroups.find((g) => g.testId === "ai-group-chat")!;
    expect(chatGroup.items[0]?.name).toBe("KI im Chat fragen");
  });

  test("Canvas AI scope excludes Page-only drafting actions and filters by active Canvas selection", () => {
    const canvasGroups = buildActionGroupsForScope("canvas");
    const allCanvasTestIds = canvasGroups.flatMap((g) =>
      g.items.flatMap((i) => [
        i.testId,
        ...(i.subItem?.map((s) => s.testId ?? "") ?? []),
      ]),
    );

    // Page-only drafting items must never appear in Canvas scope.
    for (const pageOnly of [
      "action-write-poem",
      "action-write-twitter-post",
      "action-write-blog-post",
      "action-write-article",
      "action-continue-writing",
      "action-write-outline",
      "action-create-headings",
      "action-brainstorm",
    ]) {
      expect(allCanvasTestIds).not.toContain(pageOnly);
    }

    const makeCanvasHost = (selectedElements: unknown[]) => {
      const edgelessRoot = document.createElement("myoxus-edgeless-root");
      const hostEl = document.createElement("div");
      hostEl.append(edgelessRoot);
      return Object.assign(hostEl, {
        command: { chain: () => ({}) },
        selection: { filter: () => [] },
        store: { getModelById: () => null },
        std: {
          getOptional: (id: unknown) =>
            id === GfxControllerIdentifier
              ? {
                  selection: { selectedElements },
                  getElementsByBound: () => [],
                }
              : null,
        },
      }) as unknown as EditorHost;
    };

    // 1. Empty Canvas drag shows only canvas-native generation + chat (3 items).
    const emptyIds = filterAIItemGroup(
      makeCanvasHost([]),
      canvasGroups,
    ).flatMap((g) => g.items.map((i) => i.testId));
    expect(emptyIds).toEqual([
      "action-brainstorm-mindmap",
      "action-create-slides",
      "action-continue-in-chat",
    ]);

    // 2. Selected Note reveals review + compact text edit + make-it-real, hides image/mindmap-expand.
    const noteIds = filterAIItemGroup(
      makeCanvasHost([{ flavour: "myoxus:note" }]),
      canvasGroups,
    ).flatMap((g) => g.items.map((i) => i.testId));
    expect(noteIds).toContain("action-summary");
    expect(noteIds).toContain("action-edit-text");
    expect(noteIds).toContain("action-translate");
    expect(noteIds).toContain("action-make-it-real");
    expect(noteIds).not.toContain("action-explain-image");
    expect(noteIds).not.toContain("action-expand-mindmap");

    // 3. Selected Image reveals image actions and hides text-edit actions.
    const imageIds = filterAIItemGroup(
      makeCanvasHost([{ flavour: "myoxus:image" }]),
      canvasGroups,
    ).flatMap((g) => g.items.map((i) => i.testId));
    expect(imageIds).toContain("action-explain-image");
    expect(imageIds).toContain("action-generate-caption");
    expect(imageIds).not.toContain("action-edit-text");
    expect(imageIds).not.toContain("action-summary");
  });

  test("CopilotTool restores previous tool on abort and ignores right-click while editing", () => {
    const panToolCtor = { toolName: "pan" };
    const setTool = vi.fn();
    let editing = false;
    const hooks: Record<string, (evt: { raw: PointerEvent }) => unknown> = {};

    const gfx = {
      selection: {
        get editing() {
          return editing;
        },
        selectedElements: [],
      },
      std: {
        store: { readonly: false },
        getOptional: () => null,
      },
      viewport: { locked: false },
      tool: {
        currentToolOption$: {
          peek: () => ({ toolType: panToolCtor, options: { panning: false } }),
        },
        setTool,
      },
    };

    const tool = new CopilotTool(gfx as any);
    (tool as any).eventTarget = {
      addHook: (name: string, fn: (evt: { raw: PointerEvent }) => unknown) => {
        hooks[name] = fn;
      },
    };
    tool.mounted();

    // While editing a note, secondary pointerDown must not hijack into CopilotTool.
    editing = true;
    expect(
      hooks.pointerDown?.({
        raw: new PointerEvent("pointerdown", { button: 2 }),
      }),
    ).toBeUndefined();
    expect(setTool).not.toHaveBeenCalled();

    // Outside editing, plain right-click activates CopilotTool and restores PanTool on abort.
    editing = false;
    expect(
      hooks.pointerDown?.({
        raw: new PointerEvent("pointerdown", { button: 2 }),
      }),
    ).toBe(false);
    expect(setTool).toHaveBeenNthCalledWith(1, CopilotTool);

    document.dispatchEvent(new PointerEvent("pointerup", { button: 2 }));
    expect(setTool).toHaveBeenNthCalledWith(2, panToolCtor, { panning: false });
  });

  test("canvas AI gating recognizes frames with empty childElements, titles, nested groups, mermaid, and connector labels", () => {
    const canvasGroups = buildActionGroupsForScope("canvas");
    const makeHost = (
      selectedElements: unknown[],
      options?: {
        boundElements?: unknown[];
        frameManager?: { resolveFrameContents: (frame: unknown) => unknown[] };
      },
    ) => {
      const edgelessRoot = document.createElement("myoxus-edgeless-root");
      const hostEl = document.createElement("div");
      hostEl.append(edgelessRoot);
      return Object.assign(hostEl, {
        command: { chain: () => ({}) },
        selection: { filter: () => [] },
        store: { getModelById: () => null },
        std: {
          getOptional: (id: unknown) => {
            if (id === GfxControllerIdentifier) {
              return {
                selection: { selectedElements },
                getElementsByBound: () => options?.boundElements ?? [],
              };
            }
            if (id === EdgelessFrameManagerIdentifier) {
              return options?.frameManager ?? null;
            }
            return null;
          },
        },
      }) as unknown as EditorHost;
    };

    const actionIds = (host: EditorHost) =>
      filterAIItemGroup(host, canvasGroups).flatMap((g) =>
        g.items.map((i) => i.testId),
      );

    // 1. Frame with empty childElements but text-bearing element in resolveFrameContents.
    const emptyChildFrame = {
      id: "frame-1",
      flavour: "myoxus:frame",
      childElements: [],
      xywh: "[0,0,800,600]",
      props: { title: { toString: () => "" } },
    };
    const resolvedShape = {
      id: "shape-1",
      type: "shape",
      text: { length: 12, toString: () => "Key takeaway" },
    };
    expect(
      actionIds(
        makeHost([emptyChildFrame], {
          frameManager: { resolveFrameContents: () => [resolvedShape] },
        }),
      ),
    ).toContain("action-summary");

    // 2. Fallback when EdgelessFrameManager is absent still checks gfx.getElementsByBound.
    expect(
      actionIds(
        makeHost([emptyChildFrame], {
          boundElements: [emptyChildFrame, resolvedShape],
        }),
      ),
    ).toContain("action-summary");

    // 3. Frame with non-empty title only.
    const titledFrame = {
      id: "frame-titled",
      flavour: "myoxus:frame",
      childElements: [],
      xywh: "[0,0,800,600]",
      props: { title: { toString: () => "Q4 Roadmap" } },
    };
    expect(actionIds(makeHost([titledFrame]))).toContain("action-summary");

    // 4. Nested group containing Mermaid diagram and labeled connector.
    const nestedGroup = {
      id: "group-1",
      type: "group",
      childElements: [
        {
          id: "mermaid-1",
          flavour: "myoxus:mermaid",
          props: {
            title: { toString: () => "Flow" },
            source: { toString: () => "flowchart LR\n  A --> B" },
          },
        },
      ],
    };
    expect(actionIds(makeHost([nestedGroup]))).toContain("action-summary");

    const labeledConnector = {
      id: "conn-1",
      type: "connector",
      labelDisplay: true,
      text: { length: 8, toString: () => "triggers" },
    };
    expect(actionIds(makeHost([labeledConnector]))).toContain("action-summary");

    const unlabeledConnector = {
      id: "conn-2",
      type: "connector",
      labelDisplay: true,
      text: { length: 0, toString: () => "" },
    };
    expect(actionIds(makeHost([unlabeledConnector]))).not.toContain(
      "action-summary",
    );
  });

  test("collectEditorSelection expands frames in presentation order, extracts mixed content and images without duplication, and createSlides rejects empty input", async () => {
    const imgBlob = new Blob(["fake-png"], { type: "image/png" });
    const noteInFrame1 = {
      id: "note-1",
      flavour: "myoxus:note",
      text: undefined,
      children: [
        {
          id: "p-1",
          flavour: "myoxus:paragraph",
          text: { toString: () => "Executive summary point" },
          children: [],
        },
      ],
    };
    const imageInFrame1 = {
      id: "img-1",
      flavour: "myoxus:image",
      props: { sourceId: "blob-slide-1", caption: "Revenue chart" },
      children: [],
    };
    const mermaidProjectedShape = {
      id: "mermaid-child-shape",
      type: "shape",
      text: { toString: () => "Should not duplicate" },
    };
    const mermaidInFrame2 = {
      id: "mermaid-2",
      flavour: "myoxus:mermaid",
      props: {
        title: { toString: () => "Architecture" },
        source: { toString: () => "flowchart TD\n  API --> DB" },
      },
      childIds: ["mermaid-child-shape"],
      childElements: [mermaidProjectedShape],
      children: [],
    };
    const groupInFrame2 = {
      id: "group-2",
      type: "group",
      childElements: [
        {
          id: "shape-2",
          type: "shape",
          text: { toString: () => "Service Mesh" },
        },
        {
          id: "conn-2",
          type: "connector",
          labelDisplay: true,
          text: { toString: () => "gRPC" },
        },
      ],
    };

    const frameSlide2 = {
      id: "frame-2",
      flavour: "myoxus:frame",
      props: {
        title: { toString: () => "Slide Two" },
        index: "a0",
        presentationIndex: "a2",
      },
      childElements: [],
    };
    const frameSlide1 = {
      id: "frame-1",
      flavour: "myoxus:frame",
      props: {
        title: { toString: () => "Slide One" },
        index: "a1",
        presentationIndex: "a1",
      },
      childElements: [],
    };

    const contentsByFrame = new Map<string, unknown[]>([
      [frameSlide1.id, [noteInFrame1, imageInFrame1]],
      [frameSlide2.id, [groupInFrame2, mermaidInFrame2, mermaidProjectedShape]],
    ]);

    const host = {
      selection: {
        find: () => null,
        filter: () => [],
      },
      store: {
        id: "doc-pres-3",
        workspace: { id: "ws-pres-3" },
        blobSync: {
          get: vi.fn(async (id: string) =>
            id === "blob-slide-1" ? imgBlob : null,
          ),
        },
        getModelById: () => null,
      },
      std: {
        getOptional: (id: unknown) => {
          if (id === GfxControllerIdentifier) {
            return {
              // Select frames out of presentation order AND overlap noteInFrame1 directly.
              selection: {
                selectedElements: [frameSlide2, noteInFrame1, frameSlide1],
              },
            };
          }
          if (id === EdgelessFrameManagerIdentifier) {
            return {
              resolveFrameContents: (frame: { id: string }) =>
                contentsByFrame.get(frame.id) ?? [],
            };
          }
          return null;
        },
      },
    } as unknown as EditorHost;

    const extracted = await collectEditorSelection(host);
    expect(extracted.attachments).toEqual([imgBlob]);
    // Slide One must precede Slide Two per presentationIndex, without duplicating noteInFrame1 or mermaid child shapes.
    const idxSlide1 = extracted.markdown.indexOf("## Slide One");
    const idxSlide2 = extracted.markdown.indexOf("## Slide Two");
    expect(idxSlide1).toBeGreaterThanOrEqual(0);
    expect(idxSlide2).toBeGreaterThan(idxSlide1);
    expect(extracted.markdown).toContain("Executive summary point");
    expect(extracted.markdown.split("Executive summary point")).toHaveLength(2);
    expect(extracted.markdown).toContain("Revenue chart");
    expect(extracted.markdown).toContain("Service Mesh");
    expect(extracted.markdown).toContain("gRPC");
    expect(extracted.markdown).toContain("flowchart TD\n  API --> DB");
    expect(extracted.markdown).not.toContain("Should not duplicate");

    // Empty canvas selection on createSlides must fail fast with localized guidance instead of calling Copilot.
    const createSlidesSpy = vi.fn();
    const prevAction = AIProvider.actions.createSlides;
    AIProvider.actions.createSlides = createSlidesSpy as never;
    try {
      const emptyHost = {
        selection: { find: () => null, filter: () => [] },
        store: { id: "doc-empty", workspace: { id: "ws-empty" } },
        std: {
          getOptional: (id: unknown) =>
            id === GfxControllerIdentifier
              ? { selection: { selectedElements: [] } }
              : null,
        },
      } as unknown as EditorHost;
      const slideSpec = COPILOT_ACTION_CATALOG.find(
        (s) => s.id === "create-slides",
      )!;
      const panelConfig = buildPanelConfigForAction(emptyHost, slideSpec);
      const finished = await new Promise<{
        type: string;
        err?: Error;
      }>((resolve) => {
        panelConfig.generateAnswer!({
          input: "   ",
          update: () => {},
          finish: (type, err) => resolve({ type, err }),
          signal: new AbortController().signal,
        });
      });
      expect(finished.type).toBe("error");
      expect(finished.err?.message).toBeTruthy();
      expect(createSlidesSpy).not.toHaveBeenCalled();
    } finally {
      AIProvider.actions.createSlides = prevAction;
    }
  });

  test("createSlides decodes SSE text-delta NDJSON chunks, supports markdown fallback, enforces vision/empty-result guards, and builds indexed slide templates", async () => {
    // 1. Streaming SSE text-delta chunks decode into canonical multi-slide snapshots.
    const slide1Json = JSON.stringify({
      page: 1,
      title: "Product Vision",
      sections: [
        {
          title: "North Star",
          content: "Unified knowledge workspace.",
          keywords: "workspace, collaboration",
        },
      ],
    });
    const slide2Json = JSON.stringify({
      page: 2,
      title: "Execution Plan",
      sections: [
        {
          title: "Phase 1",
          content: "Canonical frame ownership.",
          keywords: "roadmap, architecture",
        },
        {
          title: "Phase 2",
          content: "Typed slide workflows.",
          keywords: "slides, ai",
        },
      ],
    });
    const sseBody = [
      `event: message\ndata: ${JSON.stringify({ type: "reasoning", textDelta: "planning" })}\n\n`,
      `event: message\ndata: ${JSON.stringify({ type: "text-delta", textDelta: slide1Json.slice(0, 24) })}\n\n`,
      `event: message\ndata: ${JSON.stringify({ type: "text-delta", textDelta: `${slide1Json.slice(24)}\n${slide2Json}\n` })}\n\n`,
      `event: done\ndata: {"type":"done"}\n\n`,
    ].join("");

    const createMessage = vi.fn(async () => "msg-slide-1");
    const createSession = vi.fn(async () => "sess-slide-1");
    const fetchTextStream = vi.fn(
      async () =>
        new Response(sseBody, {
          status: 200,
          headers: { "content-type": "text/event-stream" },
        }),
    );
    const blobSet = vi.fn(async () => "blob-slide-img");
    const blobUpload = vi.fn(async () => true);

    const dispose = setupAIProvider(
      {
        createMessage,
        createSession,
        fetchTextStream,
        fetchFile: vi.fn(),
      } as unknown as CopilotClient,
      { open: vi.fn() } as never,
      {
        session: {
          account$: {
            value: null,
            subscribe: () => ({ unsubscribe: () => {} }),
          },
        },
      } as never,
      {
        workspace: {
          docCollection: {
            blobSync: { set: blobSet, upload: blobUpload },
          },
        },
      } as never,
    );
    disposers.push(dispose);

    const stream = AIProvider.actions.createSlides!({
      workspaceId: "ws-1",
      docId: "doc-1",
      input: "Roadmap notes",
      contents: ["Roadmap notes"],
      images: [],
      stream: true,
    }) as AsyncIterable<string>;

    const snapshots: string[] = [];
    for await (const snapshot of stream) {
      snapshots.push(snapshot);
    }
    expect(snapshots.length).toBeGreaterThanOrEqual(1);
    const parsedFromStream = parseSlideDeckOutline(snapshots.at(-1)!);
    expect(parsedFromStream).toHaveLength(2);
    expect(parsedFromStream[0]).toMatchObject({
      isCover: true,
      title: "Product Vision",
      sections: [
        {
          title: "North Star",
          content: "Unified knowledge workspace.",
          keywords: "workspace, collaboration",
        },
      ],
    });
    expect(parsedFromStream[1]).toMatchObject({
      isCover: false,
      title: "Execution Plan",
    });
    expect(parsedFromStream[1]!.sections).toHaveLength(2);

    // 2. Indented markdown bullet outline fallback (with optional code fences).
    const fencedOutline = [
      "```markdown",
      "- Overview",
      "  - Problem",
      "    - Fragmented tooling slows teams down.",
      "- Solution",
      "  - Unified Canvas",
      "    - Live slides inside Edgeless.",
      "```",
    ].join("\n");
    const parsedFallback = parseSlideDeckOutline(fencedOutline);
    expect(parsedFallback).toHaveLength(2);
    expect(parsedFallback[0]!.isCover).toBe(true);
    expect(parsedFallback[0]!.sections[0]).toEqual({
      title: "Problem",
      content: "Fragmented tooling slows teams down.",
      keywords: "",
    });
    expect(parsedFallback[1]!.title).toBe("Solution");
    expect(parsedFallback[1]!.sections[0]!.content).toBe(
      "Live slides inside Edgeless.",
    );

    // 3. renderSlidesPreview returns null on empty/unparseable output and renders valid slides.
    expect(renderSlidesPreview("")).toBeNull();
    expect(renderSlidesPreview("plain prose without slides")).toBeNull();
    expect(isValidElement(renderSlidesPreview(snapshots.at(-1)!))).toBe(true);

    // 4. Empty output triggers recoverable error state, and attachment gating separates text+image vs image-only frames.
    const slideSpec = COPILOT_ACTION_CATALOG.find(
      (s) => s.id === "create-slides",
    )!;
    const prevCreateSlides = AIProvider.actions.createSlides;
    const capturedOpts: Array<{ attachments?: Blob[] }> = [];
    AIProvider.actions.createSlides = ((opts: { attachments?: Blob[] }) => {
      capturedOpts.push(opts);
      return {
        async *[Symbol.asyncIterator]() {
          yield "";
        },
      };
    }) as never;

    try {
      const imgBlob = new Blob(["png"], { type: "image/png" });
      const makeSlideHost = (selectedElements: unknown[]) =>
        ({
          selection: { find: () => null, filter: () => [] },
          store: {
            id: "doc-s",
            workspace: { id: "ws-s" },
            blobSync: { get: vi.fn(async () => imgBlob) },
            getModelById: () => null,
          },
          std: {
            getOptional: (id: unknown) =>
              id === GfxControllerIdentifier
                ? { selection: { selectedElements } }
                : null,
          },
        }) as unknown as EditorHost;

      // Text + image selection omits binary blobs and fails cleanly on empty model output.
      const mixedHost = makeSlideHost([
        {
          id: "note-m",
          flavour: "myoxus:note",
          text: { toString: () => "Slide topic" },
          children: [],
        },
        {
          id: "img-m",
          flavour: "myoxus:image",
          props: { sourceId: "blob-m" },
          children: [],
        },
      ]);
      const mixedFinish = await new Promise<{ type: string; err?: Error }>(
        (resolve) => {
          buildPanelConfigForAction(mixedHost, slideSpec).generateAnswer!({
            input: "",
            update: () => {},
            finish: (type, err) => resolve({ type, err }),
            signal: new AbortController().signal,
          });
        },
      );
      expect(mixedFinish.type).toBe("error");
      expect(mixedFinish.err?.message).toBeTruthy();
      expect(capturedOpts[0]?.attachments).toEqual([]);

      // Image-only selection forwards the image blob.
      const imageOnlyHost = makeSlideHost([
        {
          id: "img-only",
          flavour: "myoxus:image",
          props: { sourceId: "blob-only" },
          children: [],
        },
      ]);
      await new Promise<void>((resolve) => {
        buildPanelConfigForAction(imageOnlyHost, slideSpec).generateAnswer!({
          input: "",
          update: () => {},
          finish: () => resolve(),
          signal: new AbortController().signal,
        });
      });
      expect(capturedOpts[1]?.attachments).toEqual([imgBlob]);
    } finally {
      AIProvider.actions.createSlides = prevCreateSlides;
    }

    // 5. buildSlideTemplate writes explicit presentationIndex and complete childElementIds.
    const built1 = await buildSlideTemplate(parsedFromStream[0]!, "a1");
    const built2 = await buildSlideTemplate(parsedFromStream[1]!, "a2");
    const surface1 = built1.content.blocks.children[0]!;
    const frame1 = surface1.children.find((b) => b.flavour === "myoxus:frame")!;
    const surface2 = built2.content.blocks.children[0]!;
    const frame2 = surface2.children.find((b) => b.flavour === "myoxus:frame")!;
    expect(frame1.props.presentationIndex).toBe("a1");
    expect(frame2.props.presentationIndex).toBe("a2");

    const expectedChildIds2 = [
      ...Object.keys(surface2.props.elements as Record<string, unknown>),
      ...surface2.children
        .filter((b) => b.flavour !== "myoxus:frame")
        .map((b) => b.id),
    ];
    expect(
      Object.keys(
        frame2.props.childElementIds as Record<string, boolean>,
      ).sort(),
    ).toEqual(expectedChildIds2.sort());
  });
});
