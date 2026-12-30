// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { AIToolsConfig } from "@myoxus/core/modules/ai-button";
import type { I18nFuncs } from "@myoxus/i18n";
import type {
  ContextWorkspaceEmbeddingStatus,
  getCopilotHistoriesQuery,
  GetCopilotRecentSessionsQuery,
  QueryChatHistoriesInput,
  RequestOptions,
} from "@myoxus/graphql";
import type { MyoxusIconExportName } from "@myoxus/icons/names";
import type { EditorHost } from "@virgultum/editor/std";
import type { GfxModel } from "@virgultum/editor/std/gfx";
import type { BlockModel } from "@virgultum/editor/store";
import type { ReactNode } from "react";

import type { ChatContextValue } from "../conversation/types";
import type { CopilotGeneratedFile, StreamObject } from "../conversation/types";
import type { AIItemGroupConfig } from "../conversation/types";
import type { CopilotClient } from "./transport";

/** Server-authoritative Copilot prompt identifiers grouped by domain. */
export const PROMPT_KEY_GROUPS = {
  chat: ["Chat With Myoxus AI"] as const,
  review: [
    "Summary",
    "Summary as title",
    "Generate a caption",
    "Summary the webpage",
    "Explain this",
    "Explain this image",
    "Explain this code",
    "Check code error",
  ] as const,
  edit: [
    "Translate to",
    "Change tone to",
    "Improve writing for it",
    "Improve grammar for it",
    "Fix spelling for it",
    "Create headings",
    "Make it longer",
    "Make it shorter",
  ] as const,
  draft: [
    "Write an article about this",
    "Write a twitter about this",
    "Write a poem about this",
    "Write a blog post about this",
    "Write outline",
    "Brainstorm ideas about this",
    "Find action items from it",
    "Continue writing",
  ] as const,
  canvas: [
    "Expand mind map",
    "Make it real",
    "Make it real with text",
    "workflow:presentation",
    "workflow:brainstorm",
  ] as const,
  image: [
    "Generate image",
    "Convert to Anime style",
    "Convert to Clay style",
    "Convert to Pixel style",
    "Convert to Sketch style",
    "Convert to sticker",
    "Upscale image",
    "Remove background",
  ] as const,
} as const;

export const PROMPT_KEYS = [
  ...PROMPT_KEY_GROUPS.chat,
  ...PROMPT_KEY_GROUPS.review,
  ...PROMPT_KEY_GROUPS.edit,
  ...PROMPT_KEY_GROUPS.draft,
  ...PROMPT_KEY_GROUPS.canvas,
  ...PROMPT_KEY_GROUPS.image,
] as const;

export type PromptKey = (typeof PROMPT_KEYS)[number];

export const TRANSLATION_LANGUAGES = [
  "English",
  "Brazilian Portuguese",
  "Spanish",
  "German",
  "French",
  "Italian",
  "Simplified Chinese",
  "Traditional Chinese",
  "Japanese",
  "Russian",
  "Korean",
] as const;

export const WRITING_TONES = [
  "Professional",
  "Informal",
  "Friendly",
  "Critical",
  "Humorous",
] as const;

export enum AIErrorType {
  GeneralNetworkError = "GeneralNetworkError",
  Unauthorized = "Unauthorized",
  RequestTimeout = "RequestTimeout",
}

export class UnauthorizedError extends Error {
  readonly type = AIErrorType.Unauthorized;
  constructor() {
    super("Unauthorized");
    this.name = "UnauthorizedError";
  }
}

export class GeneralNetworkError extends Error {
  readonly type = AIErrorType.GeneralNetworkError;
  readonly code?: string;
  constructor(message = "Network error", code?: string) {
    super(message);
    this.name = "GeneralNetworkError";
    this.code = code;
  }
}

export class RequestTimeoutError extends Error {
  readonly type = AIErrorType.RequestTimeout;
  constructor(message = "Request timeout") {
    super(message);
    this.name = "RequestTimeoutError";
  }
}

export type AIError =
  UnauthorizedError | GeneralNetworkError | RequestTimeoutError;

export type AIUserInfo = {
  readonly id: string;
  readonly email: string;
  readonly name: string;
  readonly avatarUrl: string | null;
};

export type AIChatParams = {
  readonly host?: EditorHost | null;
  readonly docId?: string;
  readonly input?: string;
  readonly mode?: "page" | "edgeless";
  readonly autoSelect?: boolean;
  readonly context?: Partial<ChatContextValue | null>;
  readonly fromAnswer?: boolean;
};

export type AISendParams = {
  readonly host?: EditorHost | null;
  readonly docId?: string;
  readonly input: string;
  readonly context?: Partial<ChatContextValue | null>;
};

export type AIEmbeddingStatus = {
  readonly embedded: number;
  readonly total: number;
};

type AbortReason = "login-required" | "server-error" | "stop" | "timeout";
type ResultKind =
  | "insert"
  | "replace"
  | "use-as-caption"
  | "add-page"
  | "add-note"
  | "continue-in-chat"
  | "discard"
  | "retry";

export type ActionEventType =
  | "started"
  | "finished"
  | "error"
  | `aborted:${AbortReason}`
  | `result:${ResultKind}`;

export type AIActionEvent = {
  readonly action: keyof VirgultumPresets.AIActions;
  readonly options: VirgultumPresets.AITextActionOptions;
  readonly event: ActionEventType;
};

export type MyoxusAIPanelState =
  "hidden" | "input" | "generating" | "finished" | "error";

export type AIActionAnswer = {
  content: string;
  streamObjects?: StreamObject[];
};

export type MyoxusAIPanelWidgetConfig = {
  answerRenderer: (answer: string, state?: MyoxusAIPanelState) => ReactNode;
  generateAnswer?: (props: {
    input: string;
    update: (answer: AIActionAnswer) => void;
    finish: (type: "success" | "error" | "aborted", err?: AIError) => void;
    signal: AbortSignal;
  }) => void;
  finishStateConfig: {
    responses: AIItemGroupConfig[];
    actions: AIItemGroupConfig[];
  };
  generatingStateConfig: {
    generatingIcon: MyoxusIconExportName;
    height?: number;
    stages?: string[];
  };
  errorStateConfig: {
    login: () => void;
    cancel: () => void;
    responses: AIItemGroupConfig[];
    error?: AIError;
  };
  hideCallback?: () => void;
  discardCallback?: () => void;
  inputCallback?: (input: string) => void;
  copy?: { allowed: boolean; onCopy: () => boolean | Promise<boolean> };
};

export type CopilotActionScope = "canvas" | "note" | "image" | "selection";
export type CopilotOutputMode =
  "stream-text" | "mindmap" | "slides" | "html" | "replace" | "insert";

export type CopilotI18nKey = keyof I18nFuncs;

export type CopilotActionGroup =
  "review" | "edit" | "draft" | "generate" | "others";

export interface CopilotActionSpec {
  readonly id: string;
  readonly group: CopilotActionGroup;
  readonly scopes: readonly CopilotActionScope[];
  /** English fallback label; UI surfaces localize through `labelKey`. */
  readonly label: string;
  readonly labelKey: CopilotI18nKey;
  readonly testId: string;
  readonly icon: MyoxusIconExportName;
  readonly actionKey: keyof VirgultumPresets.AIActions;
  readonly promptKey: PromptKey;
  readonly outputMode: CopilotOutputMode;
  readonly regenerate?: boolean;
  readonly beta?: boolean;
  readonly subChoices?: readonly {
    readonly key: string;
    readonly label: string;
    readonly labelKey: CopilotI18nKey;
    readonly testId?: string;
    readonly paramKey: "lang" | "tone";
  }[];
  readonly when?: (host: EditorHost) => boolean;
}

type DirectTextActionKey =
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

type ActionFn<Opts extends { stream?: boolean }> = <T extends Opts>(
  options: T,
) => T["stream"] extends true ? VirgultumPresets.TextStream : Promise<string>;

type ChatHistoriesOpts = RequestOptions<
  typeof getCopilotHistoriesQuery
>["variables"]["options"];

type ContextMethodsFromClient = Pick<
  CopilotClient,
  | "createContext"
  | "listContext"
  | "listContextObject"
  | "addContextDoc"
  | "removeContextDoc"
  | "addContextBlob"
  | "removeContextBlob"
  | "addContextFile"
  | "removeContextFile"
  | "retryContextFile"
  | "matchContext"
  | "applyDocUpdates"
>;

type SessionMethodsFromClient = Pick<
  CopilotClient,
  | "createSession"
  | "createSessionWithHistory"
  | "updateSession"
  | "getSession"
  | "exportMessage"
>;

declare global {
  // oxlint-disable-next-line typescript/no-namespace
  namespace VirgultumPresets {
    type TrackerControl =
      "format-bar" | "slash-menu" | "chat-send" | "block-action-bar";
    type TrackerWhere =
      "chat-panel" | "inline-chat-panel" | "ai-panel" | "ai-chat-block";
    type TrackerOptions = { control?: TrackerControl; where?: TrackerWhere };

    type AIDocContextOption = Record<
      | "docId"
      | "docTitle"
      | "docContent"
      | "tags"
      | "createDate"
      | "updatedDate",
      string
    >;

    type AIFileContextOption = Record<
      "blobId" | "fileName" | "fileType" | "fileContent",
      string
    >;

    type AIRecentSession = NonNullable<
      NonNullable<
        GetCopilotRecentSessionsQuery["currentUser"]
      >["copilot"]["chats"]["edges"][number]
    >["node"];

    type AIDocsAndFilesContext = Partial<
      Awaited<ReturnType<CopilotClient["listContextObject"]>>
    >;

    type AITextActionOptions = {
      workspaceId: string;
      docId?: string;
      input?: string;
      stream?: boolean;
      attachments?: Array<string | File | Blob>;
      signal?: AbortSignal;
      retry?: boolean;
      requestId?: string;
      messageId?: string;
      responseId?: string;
      expectedStreamId?: string;
      onMessageCreated?: (messageId: string) => void | Promise<void>;
      host?: EditorHost;
      models?: Array<BlockModel | GfxModel>;
      control?: TrackerControl;
      where?: TrackerWhere;
    };

    type AIForkChatSessionOptions = {
      workspaceId: string;
      docId: string;
      sessionId: string;
      latestMessageId?: string;
    };

    type TextStream = {
      [Symbol.asyncIterator](): AsyncIterableIterator<string>;
    };

    type AIActionTextResponse<T extends AITextActionOptions> =
      T["stream"] extends true ? TextStream : Promise<string>;

    type SemanticSearchState =
      "unknown" | "available" | "unconfigured" | "processing" | "unavailable";

    type RetrievalStatusDetail = {
      available: boolean;
      nativeSearchAvailable?: boolean;
      semanticAvailable?: boolean;
      semanticState?: SemanticSearchState;
      toolsSupported?: boolean;
      availableTools?: string[];
    };

    type ChatOptions = AITextActionOptions & {
      sessionId?: string;
      isRootSession?: boolean;
      reasoning?: boolean;
      reasoningEffort?: string;
      toolsConfig?: AIToolsConfig;
      modelId?: string;
      onRetrievalStatus?: (available: boolean) => void;
      onRetrievalDetail?: (detail: RetrievalStatusDetail) => void;
      contexts?: {
        docs?: AIDocContextOption[];
        files?: AIFileContextOption[];
        selectedMarkdown?: string;
        selectedSnapshot?: unknown;
        html?: string;
        selectedDocIds?: string[];
      };
      params?: Record<string, unknown>;
    };

    type AIActions = Record<
      DirectTextActionKey,
      ActionFn<AITextActionOptions>
    > & {
      chat: ActionFn<ChatOptions>;
      translate: ActionFn<
        AITextActionOptions & { lang: (typeof TRANSLATION_LANGUAGES)[number] }
      >;
      changeTone: ActionFn<
        AITextActionOptions & { tone: (typeof WRITING_TONES)[number] }
      >;
      brainstormMindmap: ActionFn<
        AITextActionOptions & { regenerate?: boolean }
      >;
      expandMindmap: ActionFn<
        AITextActionOptions & { mindmap: string; content: string }
      >;
      createSlides: ActionFn<
        AITextActionOptions & {
          contents: string[];
          images: Array<{ id: string; url: string }>;
        }
      >;
    };

    type AICreateSessionOptions = {
      workspaceId: string;
      promptName: PromptKey;
      docId?: string;
      sessionId?: string;
      retry?: boolean;
      pinned?: boolean;
      reuseLatestChat?: boolean;
    };

    type AIHistoryService = {
      chats: (
        ws: string,
        doc?: string,
        opts?: ChatHistoriesOpts,
      ) => ReturnType<CopilotClient["getSessions"]>;
      actions: (
        ws: string,
        doc?: string,
        opts?: QueryChatHistoriesInput,
      ) => ReturnType<CopilotClient["getHistories"]>;
      ids: (
        ws: string,
        doc?: string,
        opts?: QueryChatHistoriesInput,
      ) => ReturnType<CopilotClient["getHistoryIds"]>;
      cleanup: (
        ws: string,
        doc: string | undefined,
        sessionIds: string[],
      ) => Promise<void>;
    };

    type AISessionService = SessionMethodsFromClient & {
      getSessions: (
        ws: string,
        doc?: string,
        opts?: ChatHistoriesOpts,
      ) => ReturnType<CopilotClient["getSessions"]>;
      getRecentSessions: (
        ws: string,
        limit?: number,
        offset?: number,
      ) => Promise<{ sessions: AIRecentSession[]; hasNextPage: boolean }>;
      downloadGeneratedFile: (
        file: CopilotGeneratedFile,
        isCurrent?: () => boolean,
      ) => Promise<void>;
    };

    type AIContextService = ContextMethodsFromClient & {
      getContextId: (ws: string, sid: string) => Promise<string | undefined>;
      getContextDocsAndFiles: (
        ws: string,
        sid: string,
        ctxId: string,
      ) => Promise<AIDocsAndFilesContext>;
      addContextTag: (args: {
        contextId: string;
        tagId: string;
        docIds: string[];
      }) => ReturnType<CopilotClient["addContextCategory"]>;
      removeContextTag: (args: {
        contextId: string;
        tagId: string;
      }) => Promise<boolean>;
      addContextCollection: (args: {
        contextId: string;
        collectionId: string;
        docIds: string[];
      }) => ReturnType<CopilotClient["addContextCategory"]>;
      removeContextCollection: (args: {
        contextId: string;
        collectionId: string;
      }) => Promise<boolean>;
      pollContextDocsAndFiles: (
        ws: string,
        sid: string,
        ctxId: string,
        onPoll: (res: AIDocsAndFilesContext) => void,
        signal?: AbortSignal,
      ) => Promise<void>;
      pollEmbeddingStatus: (
        ws: string,
        onPoll: (res: ContextWorkspaceEmbeddingStatus) => void,
        signal?: AbortSignal,
      ) => Promise<void>;
    };

    type AIPhotoEngineService = {
      searchImages: (opts: {
        width: number;
        height: number;
        query: string;
      }) => Promise<string[]>;
    };

    type AIEmbeddingService = {
      getEmbeddingStatus: (ws: string) => Promise<AIEmbeddingStatus | null>;
    };
  }
}
