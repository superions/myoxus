// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { UserFriendlyError } from "@myoxus/error";
import {
  ContextEmbedStatus,
  type ContextWorkspaceEmbeddingStatus,
} from "@myoxus/graphql";
import { type I18nInstance, SUPPORTED_LANGUAGES } from "@myoxus/i18n";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { signal } from "@preact/signals-core";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { EdgelessFrameManagerIdentifier } from "@virgultum/editor/blocks/frame";
import type { EditorHost } from "@virgultum/editor/std";
import { TextSelection } from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { isValidElement } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { ConversationComposer } from "../conversation/composer";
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
import type { PresentationTemplateApplyPayload } from "@virgultum/editor/fragments/frame-panel";

import {
  buildSlideTemplate,
  parseSlideDeckOutline,
  selectLayoutForSlideSpec,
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

  test("ConversationComposer renders text selection as one compact expandable chip without duplicating input or attaching whole doc, and separates search/tool notices", async () => {
    const origFonts = Object.getOwnPropertyDescriptor(document, "fonts");
    if (!document.fonts) {
      Object.defineProperty(document, "fonts", {
        configurable: true,
        value: {
          addEventListener: () => {},
          removeEventListener: () => {},
          ready: Promise.resolve(),
        },
      });
    }
    const modelsSignal = signal<
      Array<{
        id: string;
        name: string;
        isDefault: boolean;
        reasoningAvailable: boolean;
        reasoningControlType?: string | null;
        reasoningLevels?: string[];
        supportsVision: boolean;
        supportsTools: boolean;
        availableTools?: string[];
      }>
    >([
      {
        id: "model-tools",
        name: "model-tools",
        isDefault: true,
        reasoningAvailable: false,
        reasoningControlType: null,
        reasoningLevels: [],
        supportsVision: true,
        supportsTools: true,
        availableTools: ["workspace_get", "read_doc", "search_docs"],
      },
    ]);
    const modelIdSignal = signal<string | undefined>("model-tools");
    const statusSignal = signal<"loading" | "ready" | "empty" | "error">(
      "ready",
    );
    const toolsConfigSignal = signal({
      searchWorkspace: true,
      readingDocs: true,
    });
    const aiModelService = {
      models: modelsSignal,
      modelId: modelIdSignal,
      effectiveModelId: "model-tools",
      status: statusSignal,
      reload: vi.fn().mockResolvedValue(undefined),
      setModel: vi.fn(),
    } as never;
    const aiToolsConfigService = {
      config: toolsConfigSignal,
      setConfig: vi.fn(),
    } as never;
    const docDisplayConfig = {
      ...makeStubDocDisplayConfig(),
      getTitle: (id: string) =>
        id === "doc-7" ? "7. Fehlerbehebung" : `Doc ${id}`,
    };
    const searchMenuConfig = {
      getDocMenuGroup: () => ({ name: "Docs", items: [] }),
      getTagMenuGroup: () => ({ name: "Tags", items: [] }),
      getCollectionMenuGroup: () => ({ name: "Collections", items: [] }),
    } as never;
    const reasoningLevelSignal = signal<string | undefined>(undefined);
    const setReasoningLevel = vi.fn((next: string | null) => {
      reasoningLevelSignal.value = next ?? undefined;
    });
    const reasoningConfig = {
      enabled: signal(false),
      setEnabled: vi.fn(),
      level: reasoningLevelSignal,
      setLevel: setReasoningLevel,
    };

    const store = new ConversationSessionStore({
      workspaceId: "ws-1",
      docId: "doc-7",
      docDisplayConfig,
      aiToolsConfigService,
      aiModelService,
    });
    disposers.push(() => {
      store.dispose();
      cleanup();
      if (origFonts) Object.defineProperty(document, "fonts", origFonts);
      else delete (document as { fonts?: unknown }).fonts;
    });

    // Start with default candidate chip, then apply text selection (as "Ask AI" does).
    store.applySession(null);
    store.setSelectionContext(
      "INFO: Lösung und Doku KI-Generiert.",
      "INFO: Lösung und Doku KI-Generiert.",
      "doc-7",
    );

    render(
      <MyoxusUIProvider>
        <ConversationComposer
          store={store}
          docDisplayConfig={docDisplayConfig}
          searchMenuConfig={searchMenuConfig}
          reasoningConfig={reasoningConfig}
          aiToolsConfigService={aiToolsConfigService}
          aiModelService={aiModelService}
        />
      </MyoxusUIProvider>,
    );

    // 1. Exactly one compact selection chip, no blockquote, no duplicated input text, no whole-doc chip.
    const selectionChip = screen.getByTestId("chat-selection-chip");
    expect(selectionChip.textContent).toMatch(
      /7\. Fehlerbehebung|com\.myoxus\.ai\.chat-panel\.text-selection-from/,
    );
    expect(screen.queryAllByTestId("chat-panel-chip")).toHaveLength(0);
    expect(screen.queryByTestId("chat-selection-quote")).toBeNull();
    expect(
      (screen.getByTestId("chat-panel-input") as HTMLTextAreaElement).value,
    ).toBe("");

    // Clicking label expands preview with full selected text.
    const previewTrigger = selectionChip.querySelector(
      '[data-myoxus-ui-role="removable-badge-label"]',
    ) as HTMLElement;
    fireEvent.click(previewTrigger);
    expect(
      (await screen.findByTestId("chat-selection-preview")).textContent,
    ).toContain("INFO: Lösung und Doku KI-Generiert.");

    // Repeated selection replaces instead of duplicating.
    store.setSelectionContext("Second selection", "Second selection", "doc-7");
    expect(screen.getAllByTestId("chat-selection-chip")).toHaveLength(1);

    // Removing the chip clears all selection state completely.
    const removeBtn = selectionChip.querySelector(
      '[data-myoxus-ui-role="removable-badge-remove"]',
    ) as HTMLElement;
    fireEvent.click(removeBtn);
    await vi.waitFor(() => {
      expect(store.quote$.value).toBe("");
      expect(store.markdown$.value).toBe("");
      expect(store.selectionSourceDocId$.value).toBeUndefined();
      expect(screen.queryByTestId("chat-selection-chip")).toBeNull();
    });

    // 2. Unconfigured embeddings + active native FTS + tool-capable model -> NO outage banner!
    AIProvider.provide("context", {
      pollEmbeddingStatus: async (
        _ws: string,
        onPoll: (status: ContextWorkspaceEmbeddingStatus) => void,
      ) => {
        onPoll({
          total: 246,
          embedded: 0,
          available: false,
          status: ContextEmbedStatus.failed,
          error: "EMBEDDING_UNCONFIGURED",
          nativeSearchAvailable: true,
        });
      },
    } as never);
    store.startEmbeddingMonitor();
    await vi.waitFor(() => {
      expect(store.semanticSearchState$.value).toBe("unconfigured");
      expect(store.nativeSearchAvailable$.value).toBe(true);
    });
    expect(
      screen.queryByTestId("chat-workspace-search-unavailable"),
    ).toBeNull();
    expect(screen.queryByTestId("chat-model-tools-disabled")).toBeNull();
    expect(
      screen.queryByTestId("chat-workspace-search-permission-denied"),
    ).toBeNull();

    // 3. Model with supportsTools=false -> shows dedicated model-tools-disabled notice, not search outage.
    // When embeddings ARE active, notice explicitly confirms semantic search remains active.
    store.semanticSearchState$.value = "available";
    modelsSignal.value = [
      {
        id: "model-tools",
        name: "model-tools",
        isDefault: true,
        reasoningAvailable: false,
        reasoningControlType: null,
        reasoningLevels: [],
        supportsVision: true,
        supportsTools: false,
        availableTools: [],
      },
    ];
    await vi.waitFor(() => {
      const notice = screen.getByTestId("chat-model-tools-disabled");
      expect(notice.getAttribute("role")).toBe("status");
      expect(notice.textContent).toMatch(
        /Semantic search \(embeddings\) remains active|model-tools-disabled-semantic-active/,
      );
      expect(
        screen.queryByTestId("chat-workspace-search-unavailable"),
      ).toBeNull();
    });

    // Preference popover hides reasoning control completely when model has no reasoning levels,
    // and exposes active semantic search status clearly.
    fireEvent.click(screen.getByTestId("chat-input-preference-trigger"));
    await screen.findByTestId("chat-input-preference");
    expect(screen.queryByTestId("chat-reasoning-level-slider")).toBeNull();
    expect(
      (await screen.findByTestId("chat-semantic-search-active")).textContent,
    ).toMatch(
      /Semantic search \(embeddings\) is active|search-status-semantic-active/,
    );

    // Switching to a model with tools + reasoning levels renders the model-specific level slider
    // and lists active tools without any disabled boolean checkbox.
    modelsSignal.value = [
      {
        id: "model-tools",
        name: "model-tools",
        isDefault: true,
        reasoningAvailable: true,
        reasoningControlType: "reasoning_effort",
        reasoningLevels: ["none", "low", "medium", "high"],
        supportsVision: true,
        supportsTools: true,
        availableTools: ["workspace_get", "read_doc", "search_docs"],
      },
    ];
    await vi.waitFor(() => {
      const sliderRoot = screen.getByTestId("chat-reasoning-level-slider");
      const thumb = sliderRoot.querySelector('[role="slider"]');
      expect(thumb?.getAttribute("aria-valuemin")).toBe("0");
      expect(thumb?.getAttribute("aria-valuemax")).toBe("4");
      expect(
        screen.getByTestId("chat-reasoning-level-value").textContent,
      ).toMatch(/Model default|reasoning-level\.default/);
      expect(
        screen.getByTestId("chat-active-tools-summary").textContent,
      ).toMatch(/Active tools|search-status-tools-active/);
    });
    // Stepping the slider via keyboard commits the selected level cleanly.
    const thumb = screen
      .getByTestId("chat-reasoning-level-slider")
      .querySelector('[role="slider"]') as HTMLElement;
    fireEvent.keyDown(thumb, { key: "ArrowRight" });
    await vi.waitFor(() => {
      expect(setReasoningLevel).toHaveBeenCalledWith("none");
      expect(
        screen.getByTestId("chat-reasoning-level-value").textContent,
      ).toMatch(/None|reasoning-level\.none/);
    });
    // Close popover before remaining search-unavailable / permission checks.
    fireEvent.click(screen.getByTestId("chat-input-preference-trigger"));

    // 4. Both native FTS and embeddings unavailable with tool-capable model -> truthful search-unavailable notice.
    store.semanticSearchState$.value = "unconfigured";
    store.nativeSearchAvailable$.value = false;
    await vi.waitFor(() => {
      expect(
        screen
          .getByTestId("chat-workspace-search-unavailable")
          .getAttribute("role"),
      ).toBe("status");
    });

    // 5. Real 403 FORBIDDEN -> permission-denied notice.
    AIProvider.provide("context", {
      pollEmbeddingStatus: async () => {
        throw new UserFriendlyError({
          status: 403,
          code: "FORBIDDEN",
          type: "FORBIDDEN",
          name: "ACTION_FORBIDDEN",
          message: "Forbidden",
        });
      },
    } as never);
    store.startEmbeddingMonitor();
    await vi.waitFor(() => {
      expect(
        screen
          .getByTestId("chat-workspace-search-permission-denied")
          .getAttribute("role"),
      ).toBe("status");
    });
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

    // 2b. Unfenced prose containing bracketed tags before a JSON deck still resolves the deck,
    //     and broken pretty-printed JSON never turns single-line section objects into empty slides.
    const proseWrappedDeck = parseSlideDeckOutline(
      'Here is [Draft] [2 slides] for your deck:\n{"slides":[{"title":"Cover","sections":[]},{"title":"Results","sections":[{"title":"Revenue","content":"Up 22%","keywords":"chart"}]}]}',
    );
    expect(proseWrappedDeck).toHaveLength(2);
    expect(proseWrappedDeck[1]!.sections[0]!.content).toBe("Up 22%");

    const brokenPrettyJson = [
      "[",
      "  {",
      '    "title": "Q4 Review",',
      '    "sections": [',
      '      { "title": "Revenue", "content": "Up 22%", "keywords": "chart" },',
      '      { "title": "Margin", "content": "Stable", "keywords": "" }',
      "    ]",
      "  },",
      '  { "title": "Truncated',
    ].join("\n");
    expect(parseSlideDeckOutline(brokenPrettyJson)).toEqual([]);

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

  test("DECK-14: AI SlideDeckBuilder couples to presentationTemplate layouts, deckRole chrome, defaultTransition, and falls back cleanly", async () => {
    const templatePayload: PresentationTemplateApplyPayload = {
      deckMeta: {
        templateId: "myoxus-executive-16x9",
        templateVersion: "1.0.0",
        aspectRatio: "16:9",
        slideSize: { width: 1600, height: 900 },
        theme: {
          primaryColor: "--myoxus-palette-line-blue",
          accentColor: "--myoxus-palette-line-blue",
          backgroundColor: "--myoxus-palette-shape-white",
          textColor: "--myoxus-palette-line-black",
          headingFont: "Poppins",
          bodyFont: "Inter",
        },
        defaultTransition: {
          type: "push",
          durationMs: 500,
          direction: "left",
        },
      },
      layouts: [
        {
          id: "title",
          role: "title",
          title: "Title Slide",
          width: 1600,
          height: 900,
          background: "--myoxus-palette-shape-white",
          elements: [
            {
              id: "bg-1",
              kind: "surface-element",
              type: "shape",
              relativeRect: [0, 0, 1600, 120],
              deckRole: "master-backdrop",
              props: { shapeType: "rect" },
            },
            {
              id: "title-ph",
              kind: "surface-element",
              type: "text",
              relativeRect: [120, 220, 1200, 160],
              props: { fontSize: 64, color: "--myoxus-palette-line-blue" },
              text: "Cover Title",
            },
            {
              id: "sub-ph",
              kind: "surface-element",
              type: "text",
              relativeRect: [120, 420, 1200, 120],
              props: { fontSize: 28, color: "--myoxus-palette-line-black" },
              text: "Subtitle",
            },
            {
              id: "num-1",
              kind: "surface-element",
              type: "text",
              relativeRect: [1460, 830, 100, 40],
              deckRole: "slide-number",
              props: { fontSize: 16 },
              text: "1 / 1",
            },
          ],
        },
        {
          id: "content",
          role: "content",
          title: "Content Slide",
          width: 1600,
          height: 900,
          elements: [
            {
              id: "chrome-1",
              kind: "surface-element",
              type: "shape",
              relativeRect: [0, 0, 1600, 16],
              deckRole: "master-chrome",
              props: { shapeType: "rect" },
            },
            {
              id: "num-2",
              kind: "surface-element",
              type: "text",
              relativeRect: [1460, 830, 100, 40],
              deckRole: "slide-number",
              props: { fontSize: 16 },
              text: "1 / 1",
            },
          ],
        },
        {
          id: "two-column",
          role: "two-column",
          title: "Two Column",
          width: 1600,
          height: 900,
          elements: [
            {
              id: "chrome-2",
              kind: "surface-element",
              type: "shape",
              relativeRect: [0, 0, 1600, 16],
              deckRole: "master-chrome",
              props: { shapeType: "rect" },
            },
            {
              id: "hdr-2",
              kind: "surface-element",
              type: "text",
              relativeRect: [96, 72, 1408, 96],
              props: { fontSize: 44 },
              text: "Heading",
            },
            {
              id: "col-l",
              kind: "surface-element",
              type: "text",
              relativeRect: [96, 210, 680, 560],
              props: { fontSize: 24 },
              text: "Left",
            },
            {
              id: "col-r",
              kind: "surface-element",
              type: "text",
              relativeRect: [824, 210, 680, 560],
              props: { fontSize: 24 },
              text: "Right",
            },
            {
              id: "num-3",
              kind: "surface-element",
              type: "text",
              relativeRect: [1460, 830, 100, 40],
              deckRole: "slide-number",
              props: { fontSize: 16 },
              text: "1 / 1",
            },
          ],
        },
        {
          id: "media-text",
          role: "media-text",
          title: "Media & Text",
          width: 1600,
          height: 900,
          elements: [
            {
              id: "chrome-3",
              kind: "surface-element",
              type: "shape",
              relativeRect: [0, 0, 1600, 16],
              deckRole: "master-chrome",
              props: { shapeType: "rect" },
            },
          ],
        },
      ],
    };

    const slides = parseSlideDeckOutline(
      [
        JSON.stringify({
          page: 1,
          title: "Q4 Strategy",
          sections: [
            {
              title: "Q4 Strategy",
              content: "Executive roadmap",
              keywords: "",
            },
          ],
        }),
        JSON.stringify({
          page: 2,
          title: "Single Focus",
          sections: [
            { title: "Velocity", content: "Ship faster.", keywords: "" },
          ],
        }),
        JSON.stringify({
          page: 3,
          title: "Two Pillars",
          sections: [
            { title: "Quality", content: "Zero regressions.", keywords: "" },
            { title: "Adoption", content: "External templates.", keywords: "" },
          ],
        }),
      ].join("\n"),
    );

    expect(
      selectLayoutForSlideSpec(slides[0]!, templatePayload.layouts).id,
    ).toBe("title");
    expect(
      selectLayoutForSlideSpec(slides[1]!, templatePayload.layouts, false).id,
    ).toBe("content");
    expect(
      selectLayoutForSlideSpec(slides[1]!, templatePayload.layouts, true).id,
    ).toBe("media-text");
    expect(
      selectLayoutForSlideSpec(slides[2]!, templatePayload.layouts).id,
    ).toBe("two-column");

    // 1. Template-backed generation stamps slideLayout, deckRole, sequential presentationIndex, and defaultTransition.
    const coverBuilt = await buildSlideTemplate(
      slides[0]!,
      "a0",
      templatePayload,
    );
    const twoColBuilt = await buildSlideTemplate(
      slides[2]!,
      "a1",
      templatePayload,
    );

    const coverSurface = coverBuilt.content.blocks.children[0]!;
    const coverFrame = coverSurface.children.find(
      (b) => b.flavour === "myoxus:frame",
    )!;
    const coverElements = Object.values(
      coverSurface.props.elements as Record<string, Record<string, unknown>>,
    );
    expect(coverFrame.props.slideLayout).toBe("title");
    expect(coverFrame.props.presentationIndex).toBe("a0");
    expect(coverFrame.props.transition).toEqual({
      type: "push",
      durationMs: 500,
      direction: "left",
    });
    expect(coverElements.some((el) => el.deckRole === "master-backdrop")).toBe(
      true,
    );
    expect(coverElements.some((el) => el.deckRole === "slide-number")).toBe(
      true,
    );
    // Generated user content leaves `deckRole` undefined so atomic design switches preserve it.
    expect(
      coverElements.some(
        (el) => el.type === "text" && el.deckRole === undefined,
      ),
    ).toBe(true);

    const twoColSurface = twoColBuilt.content.blocks.children[0]!;
    const twoColFrame = twoColSurface.children.find(
      (b) => b.flavour === "myoxus:frame",
    )!;
    const twoColElements = Object.values(
      twoColSurface.props.elements as Record<string, Record<string, unknown>>,
    );
    expect(twoColFrame.props.slideLayout).toBe("two-column");
    expect(twoColFrame.props.presentationIndex).toBe("a1");
    expect(twoColFrame.props.transition).toEqual({
      type: "push",
      durationMs: 500,
      direction: "left",
    });
    expect(twoColElements.some((el) => el.deckRole === "master-chrome")).toBe(
      true,
    );
    expect(twoColElements.some((el) => el.deckRole === "slide-number")).toBe(
      true,
    );
    expect(twoColBuilt.images).toEqual([]);

    // 2. Clean fallback when no presentation template is assigned.
    const fallbackBuilt = await buildSlideTemplate(slides[1]!, "a2", null);
    const fallbackSurface = fallbackBuilt.content.blocks.children[0]!;
    const fallbackFrame = fallbackSurface.children.find(
      (b) => b.flavour === "myoxus:frame",
    )!;
    expect(fallbackFrame.props.slideLayout).toBeUndefined();
    expect(fallbackFrame.props.transition).toBeUndefined();
    expect(fallbackFrame.props.presentationIndex).toBe("a2");
    expect(fallbackBuilt.images.length).toBeGreaterThanOrEqual(1);
  });

  test("setupAIProvider exposes AIProvider.presentationTemplate service and fetches descriptor.layoutsUrl", async () => {
    const fetchPresentationLayoutsPayload = vi.fn(async () => ({
      templateId: "tpl-clean",
      slug: "myoxus-clean-16x9",
      revisionId: "rev-1",
      version: "1.0.0",
      title: "Clean",
      presentation: {
        aspectRatio: "16:9",
        slideSize: { width: 960, height: 540 },
        theme: {
          primaryFont: "Inter",
          background: "#ffffff",
          foreground: "#0f172a",
          accent: "#2563eb",
        },
        layouts: [],
      },
      yjsUpdateBase64: "",
      assets: [],
    }));
    const listPresentationTemplates = vi.fn(async () => [
      {
        templateId: "tpl-clean",
        slug: "myoxus-clean-16x9",
        revisionId: "rev-1",
        version: "1.0.0",
        title: "Clean",
        description: null,
        category: "presentations",
        tags: [],
        aspectRatio: "16:9",
        slideSize: { width: 960, height: 540 },
        theme: {
          primaryFont: "Inter",
          headingFont: null,
          background: "#ffffff",
          foreground: "#0f172a",
          accent: "#2563eb",
          palette: [],
        },
        coverUrl: "/api/templates/revisions/rev-1/preview",
        layoutsUrl: "/api/templates/revisions/rev-1/layouts?workspaceId=ws-1",
        layouts: [],
        updatedAt: null,
      },
    ]);

    const dispose = setupAIProvider(
      {} as never,
      { open: vi.fn() } as never,
      {
        session: {
          account$: {
            value: null,
            subscribe: () => ({ unsubscribe: () => {} }),
          },
        },
      } as never,
      { workspace: { flavour: "myoxus", docCollection: {} } } as never,
      {
        listPresentationTemplates,
        fetchPresentationLayoutsPayload,
      } as never,
    );
    disposers.push(dispose);

    expect(typeof AIProvider.presentationTemplate).toBe("function");
    await AIProvider.presentationTemplate!("myoxus-clean-16x9");
    expect(fetchPresentationLayoutsPayload).toHaveBeenCalledWith(
      "/api/templates/revisions/rev-1/layouts?workspaceId=ws-1",
    );

    // A newer provider registration is not cleared when an older disposer runs.
    const newerResolver = vi.fn(async () => null);
    AIProvider.provide("presentationTemplate", newerResolver);
    dispose();
    expect(AIProvider.presentationTemplate).toBe(newerResolver);
  });

  test("buildSlideTemplate serializes master connectors and groups with remapped IDs and YMap children", async () => {
    const templateWithGroupAndConnector = {
      deckMeta: {
        templateId: "custom-master",
        aspectRatio: "16:9" as const,
        slideSize: { width: 1600, height: 900 },
        theme: {
          backgroundColor: "#ffffff",
          textColor: "#0f172a",
          primaryColor: "#2563eb",
        },
      },
      layouts: [
        {
          id: "title",
          role: "title",
          title: "Title",
          width: 1600,
          height: 900,
          background: "#ffffff",
          elements: [
            {
              id: "m-box-a",
              kind: "surface-element" as const,
              type: "shape",
              deckRole: "master-chrome" as const,
              relativeRect: [40, 40, 120, 40] as const,
              props: { shapeType: "rect", filled: true, fillColor: "#2563eb" },
            },
            {
              id: "m-box-b",
              kind: "surface-element" as const,
              type: "shape",
              deckRole: "master-chrome" as const,
              relativeRect: [220, 40, 120, 40] as const,
              props: { shapeType: "rect", filled: true, fillColor: "#2563eb" },
            },
            {
              id: "m-conn",
              kind: "surface-element" as const,
              type: "connector",
              deckRole: "master-chrome" as const,
              relativeRect: [160, 60, 60, 1] as const,
              props: { strokeColor: "#2563eb" },
              connectorEndpoints: {
                sourceId: "m-box-a",
                sourcePosition: [1, 0.5] as const,
                targetId: "m-box-b",
                targetPosition: [0, 0.5] as const,
              },
            },
            {
              id: "m-group",
              kind: "surface-element" as const,
              type: "group",
              deckRole: "master-chrome" as const,
              relativeRect: [40, 40, 300, 40] as const,
              props: { title: "Header chrome" },
              groupChildIds: ["m-box-a", "m-box-b", "m-conn"],
            },
          ],
        },
      ],
    };

    const built = await buildSlideTemplate(
      {
        title: "Cover",
        isCover: true,
        sections: [{ title: "Intro", content: "Body", keywords: "" }],
      },
      "a0",
      templateWithGroupAndConnector,
    );
    const surface = built.content.blocks.children[0]!;
    const frame = surface.children.find((b) => b.flavour === "myoxus:frame")!;
    const surfaceElements = surface.props.elements as Record<
      string,
      Record<string, unknown>
    >;
    const values = Object.values(surfaceElements);
    const group = values.find((el) => el.type === "group");
    const connector = values.find((el) => el.type === "connector");
    const shapes = values.filter((el) => el.type === "shape");

    expect(group).toBeDefined();
    expect(group!.xywh).toBeUndefined();
    expect(group!.title).toEqual({
      "myoxus:surface:text": true,
      delta: [{ insert: "Header chrome" }],
    });
    const ymap = group!.children as {
      "myoxus:surface:ymap": boolean;
      json: Record<string, boolean>;
    };
    expect(ymap["myoxus:surface:ymap"]).toBe(true);
    const shapeIds = new Set(shapes.map((s) => s.id as string));
    expect(connector).toBeDefined();
    expect(shapeIds.has((connector!.source as { id: string }).id)).toBe(true);
    expect(shapeIds.has((connector!.target as { id: string }).id)).toBe(true);
    expect(ymap.json[connector!.id as string]).toBe(true);

    // Frame childElementIds contains the top-level group, not its grouped children.
    const frameChildIds = frame.props.childElementIds as Record<
      string,
      boolean
    >;
    expect(frameChildIds[group!.id as string]).toBe(true);
    expect(frameChildIds[connector!.id as string]).toBeUndefined();
    for (const s of shapes) {
      expect(frameChildIds[s.id as string]).toBeUndefined();
    }
  });

  test("buildSlideTemplate skips disallowed surface block flavours, keeps backdrop group children in a0 order, and removes cross-bucket overlay group children from frame childElementIds", async () => {
    const template = {
      deckMeta: {
        templateId: "edge-master",
        aspectRatio: "16:9" as const,
        slideSize: { width: 1600, height: 900 },
        theme: {
          backgroundColor: "#ffffff",
          textColor: "#0f172a",
          primaryColor: "#2563eb",
        },
      },
      layouts: [
        {
          id: "content",
          role: "content",
          title: "Content",
          width: 1600,
          height: 900,
          background: "#ffffff",
          elements: [
            {
              id: "bg-panel",
              kind: "surface-element" as const,
              type: "shape",
              relativeRect: [0, 0, 1600, 900] as const,
              props: { shapeType: "rect", filled: true, fillColor: "#f8fafc" },
            },
            {
              id: "bg-group",
              kind: "surface-element" as const,
              type: "group",
              deckRole: "master-backdrop" as const,
              relativeRect: [0, 0, 1600, 900] as const,
              props: { title: "Backdrop" },
              groupChildIds: ["bg-panel"],
            },
            {
              id: "bad-latex",
              kind: "block" as const,
              type: "myoxus:latex",
              deckRole: "master-chrome" as const,
              relativeRect: [20, 20, 120, 40] as const,
              props: { latex: "x^2" },
            },
            {
              id: "bad-surface-ref",
              kind: "block" as const,
              type: "myoxus:surface-ref",
              deckRole: "master-chrome" as const,
              relativeRect: [20, 80, 120, 40] as const,
              props: { reference: "ref-1" },
            },
            {
              id: "footer-pill",
              kind: "surface-element" as const,
              type: "shape",
              deckRole: "master-chrome" as const,
              relativeRect: [1480, 840, 80, 32] as const,
              props: { shapeType: "rect", filled: true, fillColor: "#e2e8f0" },
            },
            {
              id: "slide-num-group",
              kind: "surface-element" as const,
              type: "group",
              deckRole: "slide-number" as const,
              relativeRect: [1480, 840, 80, 32] as const,
              props: { title: "Slide Number Badge" },
              groupChildIds: ["footer-pill"],
            },
          ],
        },
      ],
    };

    const built = await buildSlideTemplate(
      {
        title: "Details",
        isCover: false,
        sections: [{ title: "Point", content: "Body text", keywords: "" }],
      },
      "a0",
      template,
    );
    const surface = built.content.blocks.children[0]!;
    const frame = surface.children.find((b) => b.flavour === "myoxus:frame")!;
    const surfaceBlockFlavours = surface.children.map((b) => b.flavour);
    expect(surfaceBlockFlavours).not.toContain("myoxus:latex");
    expect(surfaceBlockFlavours).not.toContain("myoxus:surface-ref");

    const surfaceElements = surface.props.elements as Record<
      string,
      Record<string, unknown>
    >;
    const values = Object.values(surfaceElements);
    const bgPanel = values.find(
      (el) => el.type === "shape" && el.fillColor === "#f8fafc",
    );
    expect(bgPanel).toBeDefined();
    expect(String(bgPanel!.index)).toMatch(/^a0/);

    const footerPill = values.find(
      (el) => el.type === "shape" && el.fillColor === "#e2e8f0",
    );
    const slideNumGroup = values.find(
      (el) => el.type === "group" && el.deckRole === "slide-number",
    );
    expect(footerPill).toBeDefined();
    expect(slideNumGroup).toBeDefined();
    const frameChildIds = frame.props.childElementIds as Record<
      string,
      boolean
    >;
    expect(frameChildIds[slideNumGroup!.id as string]).toBe(true);
    expect(frameChildIds[footerPill!.id as string]).toBeUndefined();
  });

  test("buildSlideTemplate rejects affine:mermaid, wraps myoxus:mermaid Text props and resets childElementIds, and preserves connectors attached to master groups", async () => {
    const template = {
      deckMeta: {
        templateId: "mermaid-and-group-conn",
        aspectRatio: "16:9" as const,
        slideSize: { width: 1600, height: 900 },
      },
      layouts: [
        {
          id: "content",
          role: "content",
          title: "Content",
          width: 1600,
          height: 900,
          background: "#ffffff",
          elements: [
            {
              id: "bad-affine-mermaid",
              kind: "block" as const,
              type: "affine:mermaid",
              deckRole: "master-chrome" as const,
              relativeRect: [20, 20, 200, 100] as const,
              props: { source: "graph LR; A-->B" },
            },
            {
              id: "good-mermaid",
              kind: "block" as const,
              type: "myoxus:mermaid",
              deckRole: "master-chrome" as const,
              relativeRect: [20, 140, 240, 120] as const,
              props: {
                source: "flowchart LR\n  A --> B",
                title: "Diagram",
                childElementIds: { "stale-id": true },
              },
            },
            {
              id: "badge-shape",
              kind: "surface-element" as const,
              type: "shape",
              deckRole: "master-chrome" as const,
              relativeRect: [40, 40, 100, 40] as const,
              props: { shapeType: "rect", filled: true, fillColor: "#2563eb" },
            },
            {
              id: "unsupported-mindmap",
              kind: "surface-element" as const,
              type: "mindmap",
              deckRole: "master-chrome" as const,
              relativeRect: [0, 0, 100, 50] as const,
              props: {},
            },
            {
              id: "master-note-with-callout",
              kind: "block" as const,
              type: "myoxus:note",
              deckRole: "master-chrome" as const,
              relativeRect: [40, 120, 200, 80] as const,
              props: {},
              richChildren: [
                {
                  flavour: "myoxus:callout",
                  props: { title: "Important" },
                  children: [],
                },
              ],
            },
            {
              id: "badge-group",
              kind: "surface-element" as const,
              type: "group",
              deckRole: "master-chrome" as const,
              relativeRect: [40, 40, 100, 40] as const,
              props: { title: "Badge" },
              groupChildIds: ["badge-shape"],
            },
            {
              id: "slide-num",
              kind: "surface-element" as const,
              type: "text",
              deckRole: "slide-number" as const,
              relativeRect: [1180, 660, 60, 24] as const,
              text: "1 / 1",
              props: {},
            },
            {
              id: "conn-from-group",
              kind: "surface-element" as const,
              type: "connector",
              deckRole: "master-chrome" as const,
              relativeRect: [140, 60, 120, 1] as const,
              props: { strokeColor: "#2563eb" },
              connectorEndpoints: {
                sourceId: "badge-group",
                sourcePosition: [1, 0.5] as const,
                targetId: "slide-num",
                targetPosition: [0, 0.5] as const,
              },
            },
          ],
        },
      ],
    };

    const built = await buildSlideTemplate(
      {
        title: "Architecture",
        isCover: false,
        sections: [{ title: "Flow", content: "Overview", keywords: "" }],
      },
      "a0",
      template,
    );
    const surface = built.content.blocks.children[0]!;
    const surfaceBlockFlavours = surface.children.map((b) => b.flavour);
    expect(surfaceBlockFlavours).not.toContain("affine:mermaid");

    const mermaidBlock = surface.children.find(
      (b) => b.flavour === "myoxus:mermaid",
    );
    expect(mermaidBlock).toBeDefined();
    expect(mermaidBlock!.props.source).toEqual({
      "$virgultum:internal:text$": true,
      delta: [{ insert: "flowchart LR\n  A --> B" }],
    });
    expect(mermaidBlock!.props.title).toEqual({
      "$virgultum:internal:text$": true,
      delta: [{ insert: "Diagram" }],
    });
    expect(mermaidBlock!.props.childElementIds).toEqual({});

    const noteBlock = built.content.blocks.children.find(
      (b) => b.flavour === "myoxus:note",
    );
    const calloutBlock = noteBlock?.children.find(
      (b) => b.flavour === "myoxus:callout",
    );
    expect(calloutBlock?.props.title).toEqual({
      "$virgultum:internal:text$": true,
      delta: [{ insert: "Important" }],
    });

    const surfaceElements = surface.props.elements as Record<
      string,
      Record<string, unknown>
    >;
    const values = Object.values(surfaceElements);
    expect(values.some((el) => el.type === "mindmap")).toBe(false);
    const group = values.find((el) => el.type === "group");
    const slideNum = values.find((el) => el.deckRole === "slide-number");
    const conn = values.find((el) => el.type === "connector");
    expect(group).toBeDefined();
    expect(slideNum).toBeDefined();
    expect(conn).toBeDefined();
    expect((conn!.source as { id: string }).id).toBe(group!.id);
    expect((conn!.target as { id: string }).id).toBe(slideNum!.id);
  });

  test("CP-B06 ConversationSessionStore rolls back pre-ACK stop/failure with selective preview revocation and enforces vision capability", async () => {
    let previewSeq = 0;
    const createObjectURL = vi
      .spyOn(URL, "createObjectURL")
      .mockImplementation(() => `blob:cp-b06-${++previewSeq}`);
    const revokeObjectURL = vi
      .spyOn(URL, "revokeObjectURL")
      .mockImplementation(() => {});

    const modelsSignal = signal([
      {
        id: "vision-model",
        name: "Vision Model",
        isDefault: true,
        reasoningAvailable: false,
        supportsVision: true,
        supportsTools: true,
      },
      {
        id: "text-model",
        name: "Text Model",
        isDefault: false,
        reasoningAvailable: false,
        supportsVision: false,
        supportsTools: true,
      },
    ]);
    const modelIdSignal = signal<string | undefined>("vision-model");
    const statusSignal = signal<"loading" | "ready" | "empty" | "error">(
      "ready",
    );
    const aiModelService = {
      models: modelsSignal,
      modelId: modelIdSignal,
      get effectiveModelId() {
        return (
          modelIdSignal.value ?? modelsSignal.value.find((m) => m.isDefault)?.id
        );
      },
      status: statusSignal,
    } as never;

    const prevChat = AIProvider.actions.chat;
    const prevContext = AIProvider.context;
    const prevHistories = AIProvider.histories;
    const prevSession = AIProvider.session;

    type ChatOpts = Parameters<NonNullable<typeof AIProvider.actions.chat>>[0];
    let chatImpl: (opts: ChatOpts) => AsyncIterable<string> = () => ({
      [Symbol.asyncIterator]: () => ({
        next: async () => ({ done: true, value: undefined }),
      }),
    });
    const chatSpy = vi.fn((opts: ChatOpts) => chatImpl(opts));
    AIProvider.provide("chat", chatSpy as never);
    AIProvider.provide("context", {
      getContextId: vi.fn(async () => null),
      getContextDocsAndFiles: vi.fn(async () => ({
        docs: [],
        files: [],
        blobs: [],
        tags: [],
        collections: [],
      })),
    } as never);
    AIProvider.provide("histories", {
      chats: vi.fn(async () => []),
      cleanup: vi.fn(async () => {}),
    } as never);
    AIProvider.provide("session", {
      getSessions: vi.fn(async () => []),
      getSession: vi.fn(async () => null),
      createSessionWithHistory: vi.fn(async () => ({
        sessionId: "sess-cp-b06",
        workspaceId: "ws-1",
        docId: "doc-1",
        pinned: false,
        messages: [],
      })),
      updateSession: vi.fn(async () => "sess-cp-b06"),
      createSession: vi.fn(),
      getRecentSessions: vi.fn(),
      exportMessage: vi.fn(),
      downloadGeneratedFile: vi.fn(),
    } as never);

    disposers.push(() => {
      if (prevChat) AIProvider.actions.chat = prevChat;
      if (prevContext) AIProvider.provide("context", prevContext);
      if (prevHistories) AIProvider.provide("histories", prevHistories);
      if (prevSession) AIProvider.provide("session", prevSession);
    });

    const store = new ConversationSessionStore({
      workspaceId: "ws-1",
      docId: "doc-1",
      docDisplayConfig: makeStubDocDisplayConfig(),
      aiToolsConfigService: { config: { value: {} } } as never,
      aiModelService,
    });
    disposers.push(() => store.dispose());

    const img1 = new File(["png1"], "first.png", { type: "image/png" });
    const img2 = new File(["png2"], "second.png", { type: "image/png" });

    // 1. Fail-closed vision guard in sendPrompt for loading/error/empty/unresolved/non-vision models.
    store.addImages([img1]);
    for (const [st, mid] of [
      ["loading", "vision-model"],
      ["error", "vision-model"],
      ["empty", "vision-model"],
      ["ready", "stale-missing-id"],
      ["ready", "text-model"],
    ] as const) {
      statusSignal.value = st;
      modelIdSignal.value = mid;
      expect(await store.sendPrompt("Describe this")).toBe(false);
    }
    expect(chatSpy).not.toHaveBeenCalled();

    // 2. Turn 1 succeeds with confirmed vision model; empty server reconcile leaves blob:cp-b06-1 active.
    statusSignal.value = "ready";
    modelIdSignal.value = "vision-model";
    chatImpl = (opts) => ({
      async *[Symbol.asyncIterator]() {
        opts.onMessageCreated?.("msg-1");
        yield JSON.stringify({ type: "text-delta", textDelta: "Turn 1 reply" });
      },
    });
    const onAck1 = vi.fn();
    expect(await store.sendPrompt("Turn 1", { onAck: onAck1 })).toBe(true);
    expect(onAck1).toHaveBeenCalledTimes(1);
    expect(createObjectURL).toHaveBeenCalledTimes(1);
    expect(revokeObjectURL).not.toHaveBeenCalled();
    expect(store.messages$.value).toHaveLength(2);

    // 3. Pre-ACK Stop where aborted iterator exits WITHOUT throwing: rolls back cleanly,
    // revokes ONLY Turn 2's preview URL, keeps preAckError$ false, preserves images/quote/chips,
    // and ignores a late onMessageCreated after abort.
    store.addImages([img2]);
    store.setSelectionContext("keep quote", "keep quote", "doc-1");
    store.chips$.value = [{ docId: "doc-1", state: "finished" }];
    let releaseSilentAbort!: () => void;
    let lateOnCreated: ((id: string) => void) | undefined;
    chatImpl = (opts) => {
      lateOnCreated = opts.onMessageCreated;
      return {
        [Symbol.asyncIterator]: () => ({
          next: async () => {
            await new Promise<void>((resolve) => {
              releaseSilentAbort = resolve;
            });
            // Intentionally exit cleanly without throwing after abort.
            return { done: true, value: undefined };
          },
        }),
      };
    };
    const onAck2 = vi.fn();
    const stopSilentPromise = store.sendPrompt("Turn 2 silent abort", {
      onAck: onAck2,
    });
    await vi.waitFor(() => expect(releaseSilentAbort).toBeDefined());
    store.stopStream();
    // Immediate rollback on stopStream() before iterator unwinds.
    expect(store.messages$.value).toHaveLength(2);
    expect(store.preAckError$.value).toBe(false);
    expect(store.status$.value).toBe("idle");
    expect(revokeObjectURL).toHaveBeenCalledExactlyOnceWith("blob:cp-b06-2");
    lateOnCreated?.("late-msg-ignored");
    releaseSilentAbort();
    expect(await stopSilentPromise).toBe(false);
    expect(onAck2).not.toHaveBeenCalled();
    expect(store.images$.value).toEqual([img2]);
    expect(store.quote$.value).toBe("keep quote");
    expect(store.chips$.value).toEqual([{ docId: "doc-1", state: "finished" }]);
    expect(store.preAckError$.value).toBe(false);
    expect(store.status$.value).toBe("idle");

    // 4. Pre-ACK Stop where aborted iterator THROWS AbortError: same clean rollback, preAckError$ stays false.
    let releaseThrowingAbort!: () => void;
    chatImpl = (opts) => ({
      [Symbol.asyncIterator]: () => ({
        next: async () => {
          await new Promise<void>((resolve) => {
            releaseThrowingAbort = resolve;
          });
          if (opts.signal?.aborted) {
            const err = new Error("aborted");
            err.name = "AbortError";
            throw err;
          }
          return { done: true, value: undefined };
        },
      }),
    });
    const stopThrowPromise = store.sendPrompt("Turn 2 throw abort", {
      onAck: onAck2,
    });
    await vi.waitFor(() => expect(releaseThrowingAbort).toBeDefined());
    store.stopStream();
    releaseThrowingAbort();
    expect(await stopThrowPromise).toBe(false);
    expect(store.messages$.value).toHaveLength(2);
    expect(store.preAckError$.value).toBe(false);
    expect(store.status$.value).toBe("idle");
    expect(revokeObjectURL).toHaveBeenLastCalledWith("blob:cp-b06-3");
    expect(revokeObjectURL).not.toHaveBeenCalledWith("blob:cp-b06-1");
    expect(store.images$.value).toEqual([img2]);

    // 5. Real pre-ACK failure: rolls back, revokes ONLY failed turn preview URL, latches preAckError$ true, preserves draft state.
    chatImpl = () => ({
      [Symbol.asyncIterator]: () => ({
        next: async () => {
          throw new Error("Network failure before ACK");
        },
      }),
    });
    expect(await store.sendPrompt("Turn 2 fail", { onAck: onAck2 })).toBe(
      false,
    );
    expect(store.messages$.value).toHaveLength(2);
    expect(store.preAckError$.value).toBe(true);
    expect(store.status$.value).toBe("error");
    expect(revokeObjectURL).toHaveBeenLastCalledWith("blob:cp-b06-4");
    expect(revokeObjectURL).not.toHaveBeenCalledWith("blob:cp-b06-1");
    expect(store.images$.value).toEqual([img2]);
    expect(store.quote$.value).toBe("keep quote");

    // 6. Post-ACK Stop preserves acknowledged user turn and its preview URL while stripping empty assistant shell.
    let releasePostAck!: () => void;
    chatImpl = (opts) => ({
      [Symbol.asyncIterator]: () => ({
        next: async () => {
          opts.onMessageCreated?.("msg-3");
          await new Promise<void>((resolve) => {
            releasePostAck = resolve;
          });
          return { done: true, value: undefined };
        },
      }),
    });
    const postAckPromise = store.sendPrompt("Turn 3 post-ack stop");
    await vi.waitFor(() =>
      expect(store.messages$.value.some((m) => m.id === "msg-3")).toBe(true),
    );
    store.stopStream();
    releasePostAck();
    expect(await postAckPromise).toBe(false);
    expect(store.messages$.value.map((m) => m.id)).toEqual([
      "msg-1",
      expect.any(String),
      "msg-3",
    ]);
    expect(store.preAckError$.value).toBe(false);
    expect(store.status$.value).toBe("idle");
    expect(revokeObjectURL).not.toHaveBeenCalledWith("blob:cp-b06-5");
    expect(revokeObjectURL).not.toHaveBeenCalledWith("blob:cp-b06-1");

    // 7. Follow-up turn sent while prior reconcileServerMessages is still in flight keeps
    // its assistant placeholder and chunks, and ignores the stale reconciliation snapshot.
    let releaseReconcile!: (
      chats: Array<{ sessionId: string; messages: unknown[] }>,
    ) => void;
    const historiesChats = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            releaseReconcile = resolve;
          }),
      )
      .mockResolvedValue([]);
    AIProvider.provide("histories", {
      chats: historiesChats,
      cleanup: vi.fn(async () => {}),
    } as never);
    chatImpl = (opts) => ({
      async *[Symbol.asyncIterator]() {
        opts.onMessageCreated?.("msg-4");
        yield JSON.stringify({ type: "text-delta", textDelta: "Turn 4" });
      },
    });
    const turn4Promise = store.sendPrompt("Turn 4");
    await vi.waitFor(() => expect(releaseReconcile).toBeDefined());
    expect(store.status$.value).toBe("success");

    // Start Turn 5 BEFORE Turn 4's server reconcile resolves.
    store.addImages([img2]);
    let releaseTurn5!: () => void;
    chatImpl = (opts) => ({
      async *[Symbol.asyncIterator]() {
        opts.onMessageCreated?.("msg-5");
        yield JSON.stringify({ type: "text-delta", textDelta: "Turn 5 reply" });
        await new Promise<void>((resolve) => {
          releaseTurn5 = resolve;
        });
      },
    });
    const turn5Promise = store.sendPrompt("Turn 5 during reconcile");
    await vi.waitFor(() => expect(releaseTurn5).toBeDefined());
    expect(store.messages$.value.at(-1)).toMatchObject({
      role: "assistant",
      streamObjects: [{ type: "text-delta", textDelta: "Turn 5 reply" }],
    });

    // Turn 4's stale reconcile resolves while Turn 5 is live: must not clobber Turn 5 or revoke its preview URL.
    releaseReconcile([
      {
        sessionId: "sess-cp-b06",
        messages: [{ id: "stale-turn-4", role: "user", content: "stale" }],
      },
    ]);
    await turn4Promise;
    expect(store.messages$.value.some((m) => m.id === "msg-5")).toBe(true);
    expect(store.messages$.value.some((m) => m.id === "stale-turn-4")).toBe(
      false,
    );
    expect(revokeObjectURL).not.toHaveBeenCalledWith("blob:cp-b06-6");

    // 8. Delayed unwind of a stopped pre-ACK turn after a subsequent retry starts must not
    // clobber the active retry stream's status or messages.
    releaseTurn5();
    await turn5Promise;

    let releaseDelayedStaleAbort!: () => void;
    chatImpl = () => ({
      [Symbol.asyncIterator]: () => ({
        next: async () => {
          await new Promise<void>((resolve) => {
            releaseDelayedStaleAbort = resolve;
          });
          return { done: true, value: undefined };
        },
      }),
    });
    const staleStoppedPromise = store.sendPrompt("Will stop before retry");
    await vi.waitFor(() => expect(releaseDelayedStaleAbort).toBeDefined());
    store.stopStream();
    expect(store.status$.value).toBe("idle");

    let releaseRetryTurn!: () => void;
    chatImpl = (opts) => ({
      async *[Symbol.asyncIterator]() {
        opts.onMessageCreated?.("msg-6");
        yield JSON.stringify({ type: "text-delta", textDelta: "Active retry" });
        await new Promise<void>((resolve) => {
          releaseRetryTurn = resolve;
        });
      },
    });
    const retryTurnPromise = store.sendPrompt("Retry turn");
    await vi.waitFor(() => expect(releaseRetryTurn).toBeDefined());
    expect(store.status$.value).toBe("transmitting");

    // Now unwind the older stopped stream while Retry turn is actively streaming.
    releaseDelayedStaleAbort();
    await staleStoppedPromise;
    expect(store.status$.value).toBe("transmitting");
    expect(store.messages$.value.at(-1)).toMatchObject({
      role: "assistant",
      streamObjects: [{ type: "text-delta", textDelta: "Active retry" }],
    });
    releaseRetryTurn();
    await retryTurnPromise;

    // 9. Session creation failure during sendPrompt surfaces pre-ACK error without rejecting unhandled.
    store.startNewThread();
    AIProvider.provide("session", {
      getSessions: vi.fn(async () => []),
      getSession: vi.fn(async () => null),
      createSessionWithHistory: vi.fn(async () => {
        throw new Error("Session creation unavailable");
      }),
      updateSession: vi.fn(),
      createSession: vi.fn(),
      getRecentSessions: vi.fn(),
      exportMessage: vi.fn(),
      downloadGeneratedFile: vi.fn(),
    } as never);
    expect(await store.sendPrompt("Fails creating session")).toBe(false);
    expect(store.status$.value).toBe("error");
    expect(store.preAckError$.value).toBe(true);
    expect(store.error$.value).not.toBeNull();

    // 10. Thread switch during slow ensureSession unlocks the new thread immediately and
    // ignores the abandoned session resolution.
    store.startNewThread();
    let releaseAbandonedSession!: (sess: {
      sessionId: string;
      workspaceId: string;
      docId: string;
      pinned: boolean;
      messages: never[];
    }) => void;
    AIProvider.provide("session", {
      getSessions: vi.fn(async () => []),
      getSession: vi.fn(async () => null),
      createSessionWithHistory: vi.fn(
        () =>
          new Promise((resolve) => {
            releaseAbandonedSession = resolve;
          }),
      ),
      updateSession: vi.fn(),
      createSession: vi.fn(),
      getRecentSessions: vi.fn(),
      exportMessage: vi.fn(),
      downloadGeneratedFile: vi.fn(),
    } as never);
    const abandonedSend = store.sendPrompt("Abandoned thread prompt");
    await vi.waitFor(() => expect(releaseAbandonedSession).toBeDefined());

    store.applySession({
      sessionId: "sess-switched",
      workspaceId: "ws-1",
      docId: "doc-1",
      pinned: false,
      messages: [],
    } as never);
    chatImpl = (opts) => ({
      async *[Symbol.asyncIterator]() {
        opts.onMessageCreated?.("msg-switched");
        yield JSON.stringify({ type: "text-delta", textDelta: "Switched ok" });
      },
    });
    expect(await store.sendPrompt("Prompt in switched thread")).toBe(true);
    releaseAbandonedSession({
      sessionId: "sess-abandoned",
      workspaceId: "ws-1",
      docId: "doc-1",
      pinned: false,
      messages: [],
    });
    expect(await abandonedSend).toBe(false);
    expect(store.session$.value?.sessionId).toBe("sess-switched");
  });

  test("CP-B06 ConversationComposer fails closed on imageInputUnsupported and surfaces recoverable preview decode errors", async () => {
    const origFonts = Object.getOwnPropertyDescriptor(document, "fonts");
    if (!document.fonts) {
      Object.defineProperty(document, "fonts", {
        configurable: true,
        value: {
          addEventListener: () => {},
          removeEventListener: () => {},
          ready: Promise.resolve(),
        },
      });
    }
    let urlCounter = 0;
    vi.spyOn(URL, "createObjectURL").mockImplementation(
      () => `blob:composer-${++urlCounter}`,
    );
    vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});

    const modelsSignal = signal([
      {
        id: "vision-model",
        name: "Vision Model",
        isDefault: true,
        reasoningAvailable: false,
        supportsVision: true,
        supportsTools: true,
      },
      {
        id: "text-only",
        name: "Text Only",
        isDefault: false,
        reasoningAvailable: false,
        supportsVision: false,
        supportsTools: true,
      },
    ]);
    const modelIdSignal = signal<string | undefined>("vision-model");
    const statusSignal = signal<"loading" | "ready" | "empty" | "error">(
      "loading",
    );
    const aiModelService = {
      models: modelsSignal,
      modelId: modelIdSignal,
      get effectiveModelId() {
        return (
          modelIdSignal.value ?? modelsSignal.value.find((m) => m.isDefault)?.id
        );
      },
      status: statusSignal,
      reload: vi.fn().mockResolvedValue(undefined),
      setModel: vi.fn(),
    } as never;
    const aiToolsConfigService = {
      config: signal({ searchWorkspace: true, readingDocs: true }),
      setConfig: vi.fn(),
    } as never;
    const docDisplayConfig = makeStubDocDisplayConfig();
    const searchMenuConfig = {
      getDocMenuGroup: () => ({ name: "Docs", items: [] }),
      getTagMenuGroup: () => ({ name: "Tags", items: [] }),
      getCollectionMenuGroup: () => ({ name: "Collections", items: [] }),
    } as never;
    const reasoningLevelSignal = signal<string | undefined>(undefined);
    const setReasoningLevel = vi.fn((next: string | null) => {
      reasoningLevelSignal.value = next ?? undefined;
    });
    const reasoningConfig = {
      enabled: signal(false),
      setEnabled: vi.fn(),
      level: reasoningLevelSignal,
      setLevel: setReasoningLevel,
    };
    const store = new ConversationSessionStore({
      workspaceId: "ws-1",
      docId: "doc-1",
      docDisplayConfig,
      aiToolsConfigService,
      aiModelService,
    });
    disposers.push(() => {
      store.dispose();
      cleanup();
      if (origFonts) Object.defineProperty(document, "fonts", origFonts);
      else delete (document as { fonts?: unknown }).fonts;
    });

    const validImage = new File(["valid"], "good.png", { type: "image/png" });
    const corruptImage = new File(["broken"], "broken.png", {
      type: "image/png",
    });
    store.addImages([validImage, corruptImage]);

    render(
      <MyoxusUIProvider>
        <ConversationComposer
          store={store}
          docDisplayConfig={docDisplayConfig}
          searchMenuConfig={searchMenuConfig}
          reasoningConfig={reasoningConfig}
          aiToolsConfigService={aiToolsConfigService}
          aiModelService={aiModelService}
        />
      </MyoxusUIProvider>,
    );

    // 1. Fail-closed across loading, error, empty, unresolved saved modelId, and supportsVision=false.
    for (const [st, mid] of [
      ["loading", "vision-model"],
      ["error", "vision-model"],
      ["empty", "vision-model"],
      ["ready", "deleted-saved-model"],
      ["ready", "text-only"],
    ] as const) {
      statusSignal.value = st;
      modelIdSignal.value = mid;
      await vi.waitFor(() => {
        expect(
          screen
            .getByTestId("chat-image-model-unsupported")
            .getAttribute("role"),
        ).toBe("status");
        expect(
          (screen.getByTestId("chat-panel-send") as HTMLButtonElement).disabled,
        ).toBe(true);
      });
    }

    // Confirmed ready vision model clears the warning and enables send.
    statusSignal.value = "ready";
    modelIdSignal.value = "vision-model";
    await vi.waitFor(() => {
      expect(screen.queryByTestId("chat-image-model-unsupported")).toBeNull();
      expect(
        (screen.getByTestId("chat-panel-send") as HTMLButtonElement).disabled,
      ).toBe(false);
    });

    // 2. Undecodable image preview error removes ONLY the corrupt image and shows recoverable alert.
    const brokenImgEl = screen.getByAltText("broken.png");
    fireEvent.error(brokenImgEl);
    await vi.waitFor(() => {
      expect(store.images$.value).toEqual([validImage]);
      const alert = screen.getByTestId("chat-image-preview-error");
      expect(alert.getAttribute("role")).toBe("alert");
    });

    // User can dismiss the error alert cleanly.
    const closeBtn = screen
      .getByTestId("chat-image-preview-error")
      .querySelector("button") as HTMLButtonElement;
    fireEvent.click(closeBtn);
    await vi.waitFor(() => {
      expect(screen.queryByTestId("chat-image-preview-error")).toBeNull();
    });
  });
});
