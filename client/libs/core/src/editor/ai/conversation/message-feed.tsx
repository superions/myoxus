// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useSignalValue } from "@myoxus/core/modules/doc-info/utils";
import type { PeekViewService } from "@myoxus/core/modules/peek-view";
import { downloadBlob } from "@myoxus/core/utils/resource";
import { useI18n } from "@myoxus/i18n";
import {
  CloseIcon,
  CodeBlockIcon,
  DeleteIcon,
  PageIcon,
  ToolIcon,
} from "@myoxus/icons/react";
import {
  Box,
  Button,
  Card,
  Group,
  IconButton,
  MyoxusText,
  Scrollable,
  Stack,
} from "@myoxus/ui-facade";
import type { NotificationService } from "@virgultum/editor/shared/services";
import type { EditorHost } from "@virgultum/editor/std";
import {
  Fragment,
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";

import type { PageAiBridge } from "../../virgultum/doc-editor/page-ai-bridge";
import { HtmlCodePreview } from "../../view-extensions/code-block-preview/html-preview";
import { AssistantReply } from "../chat-panel/message/assistant";
import { ArtifactSkeleton } from "../components/ai-artifact-skeleton";
import { ReasoningSection } from "../components/ai-message-content/reasoning";
import {
  HighlightedCode,
  StoredAnswerText,
} from "../components/ai-message-content/stored-answer-text";
import { StoredToolView } from "../components/ai-message-content/stored-tool-view";
import {
  ArtifactCardView,
  CodeArtifactControls,
} from "../components/ai-tools/artifact-view";
import {
  type ArtifactPreviewPayload,
  ChatPreviewContext,
  type ChatPreviewController,
  useChatPreview,
} from "../components/ai-tools/preview-context";
import { toolFailedCard } from "../components/ai-tools/tool-cards";
import {
  ChatConversation,
  ChatConversationLayout,
  ChatDisclaimer,
  ChatScrollToLatest,
  ChatUserMessage,
} from "../components/message-chrome";
import {
  AIProvider,
  copyText,
  mergeStreamObjects,
  type MyoxusAIPanelState,
} from "../engine";
import type { ConversationSessionStore } from "./conversation-store";
import type {
  CopilotGeneratedFile,
  DocDisplayConfig,
  StreamObject,
  ToolError,
} from "./types";

type ToolPart = Extract<StreamObject, { type: "tool-call" | "tool-result" }>;

const isToolErr = (v: unknown): v is ToolError =>
  Boolean(
    v && typeof v === "object" && (v as { type?: unknown }).type === "error",
  );

type TextRenderer = (text: string, annotation?: boolean) => ReactNode;
type ToolRenderer = (data: ToolPart) => ReactNode;

export type StreamPartsProps = {
  readonly answer: readonly StreamObject[];
  readonly state: MyoxusAIPanelState;
  readonly showReasoning: boolean;
  readonly reasoningIdentity?: ReactNode;
  readonly renderText: TextRenderer;
  readonly renderTool: ToolRenderer;
};

/** Projects merged stream entries into ordered markdown, reasoning, and tool nodes. */
export function StreamParts(props: StreamPartsProps) {
  const entries = useMemo(
    () => mergeStreamObjects(props.answer),
    [props.answer],
  );
  const tailIdx = entries.length - 1;
  return (
    <Stack gap="xs">
      {entries.map((entry, idx) => {
        if (entry.type === "text-delta") {
          return (
            <Fragment key={`txt-${idx}`}>
              {props.renderText(entry.textDelta)}
            </Fragment>
          );
        }
        if (entry.type === "reasoning") {
          if (!props.showReasoning) return null;
          return (
            <ReasoningSection
              key={`rsn-${idx}`}
              identity={idx === 0 ? props.reasoningIdentity : undefined}
              followedByContent={idx < tailIdx}
              generating={props.state === "generating" && idx === tailIdx}
            >
              {props.renderText(entry.textDelta, true)}
            </ReasoningSection>
          );
        }
        return (
          <Fragment key={entry.toolCallId}>{props.renderTool(entry)}</Fragment>
        );
      })}
    </Stack>
  );
}

function LiveCodeArtifactCard({
  part,
  notifications,
}: {
  part: ToolPart;
  notifications?: NotificationService;
}) {
  const t = useI18n();
  const preview = useChatPreview();
  const ownerId = useId();
  const [mode, setMode] = useState<"preview" | "code">("preview");

  if (part.type === "tool-call") {
    return (
      <ArtifactCardView
        icon={<CodeBlockIcon />}
        title={String(part.args?.title ?? "Artifact")}
        loading
      />
    );
  }

  const out = part.result as
    { title?: string; html?: string; size?: number } | ToolError | null;
  if (!out || isToolErr(out) || typeof out.html !== "string") {
    return toolFailedCard({
      icon: <ToolIcon />,
      name: isToolErr(out) ? out.message : "Code artifact failed",
    });
  }

  const title = out.title || String(part.args?.title ?? "HTML Artifact");
  const html = out.html;

  const openPanel = () => {
    if (!preview) return;
    preview.openPreview(ownerId, {
      title,
      icon: <CodeBlockIcon />,
      controls: (
        <CodeArtifactControls
          mode={mode}
          setMode={setMode}
          copy={() =>
            copyText(html).then((ok) => {
              if (ok) notifications?.toast(t["Copied to clipboard"]());
              return ok;
            })
          }
          download={() => {
            downloadBlob(
              new Blob([html], { type: "text/html;charset=utf-8" }),
              `${title.replace(/[^a-z0-9-_]+/gi, "-") || "artifact"}.html`,
            );
          }}
        />
      ),
      content:
        mode === "preview" ? (
          <HtmlCodePreview source={html} />
        ) : (
          <HighlightedCode source={html} language="html" />
        ),
    });
  };

  return (
    <ArtifactCardView
      icon={<CodeBlockIcon />}
      title={title}
      loading={false}
      open={preview ? openPanel : undefined}
    />
  );
}

function LiveDocComposeCard({
  part,
  host,
  pageBridge,
}: {
  part: ToolPart;
  host?: EditorHost | null;
  pageBridge?: PageAiBridge | null;
}) {
  const preview = useChatPreview();
  const ownerId = useId();

  if (part.type === "tool-call") {
    return <ArtifactSkeleton icon={<PageIcon />} />;
  }

  const out = part.result as
    { title?: string; markdown?: string } | ToolError | null;
  if (!out || isToolErr(out) || typeof out.markdown !== "string") {
    return toolFailedCard({
      icon: <PageIcon />,
      name: isToolErr(out) ? out.message : "Document composition failed",
    });
  }

  const title = out.title || String(part.args?.title ?? "Document draft");
  const markdown = out.markdown;

  return (
    <ArtifactCardView
      icon={<PageIcon />}
      title={title}
      loading={false}
      open={
        preview
          ? () =>
              preview.openPreview(ownerId, {
                title,
                icon: <PageIcon />,
                content: (
                  <StoredAnswerText
                    host={host}
                    pageBridge={pageBridge}
                    text={markdown}
                  />
                ),
              })
          : undefined
      }
    />
  );
}

export interface StreamObjectsViewProps {
  answer: readonly StreamObject[];
  state: MyoxusAIPanelState;
  host?: EditorHost | null;
  pageBridge?: PageAiBridge | null;
  independentMode?: boolean;
  docDisplayConfig?: DocDisplayConfig;
  peekViewService?: PeekViewService;
  notificationService?: NotificationService;
  messageId?: string;
  generatedFiles?: CopilotGeneratedFile[];
  reasoningIdentity?: ReactNode;
  readOnly?: boolean;
  onOpenDoc?: (docId: string) => void;
}

/** Projects live SSE assistant replies including HTML/code and document tools. */
export function StreamObjectsView(props: StreamObjectsViewProps) {
  const renderRichText = useCallback(
    (text: string, annotation?: boolean) => (
      <StoredAnswerText
        host={props.host}
        pageBridge={props.pageBridge}
        text={text}
        annotation={annotation}
      />
    ),
    [props.host, props.pageBridge],
  );

  return (
    <StreamParts
      answer={props.answer}
      state={props.state}
      showReasoning
      reasoningIdentity={props.reasoningIdentity}
      renderText={renderRichText}
      renderTool={(part) => {
        if (part.toolName === "code_artifact") {
          return (
            <LiveCodeArtifactCard
              part={part}
              notifications={props.notificationService}
            />
          );
        }
        if (part.toolName === "doc_compose") {
          return (
            <LiveDocComposeCard
              part={part}
              host={props.host}
              pageBridge={props.pageBridge}
            />
          );
        }
        return (
          <StoredToolView
            data={part}
            host={props.host}
            pageBridge={props.pageBridge}
            independentMode={props.independentMode}
            docDisplayService={props.docDisplayConfig}
            peekViewService={props.peekViewService}
            notificationService={props.notificationService}
            readOnly={props.readOnly}
            generating={props.state === "generating"}
            renderRichText={(txt) => renderRichText(txt)}
            messageId={props.messageId}
            generatedFiles={props.generatedFiles}
            downloadSavedFile={AIProvider.session?.downloadGeneratedFile}
            onOpenDoc={props.onOpenDoc}
          />
        );
      }}
    />
  );
}

export interface ConversationFeedProps {
  store: ConversationSessionStore;
  host?: EditorHost | null;
  pageBridge?: PageAiBridge | null;
  independentMode?: boolean;
  docDisplayConfig?: DocDisplayConfig;
  peekViewService?: PeekViewService;
  notificationService: NotificationService;
  onOpenDoc?: (docId: string) => void;
  composer: ReactNode;
  showClearAction?: boolean;
}

/**
 * Shared scrollable conversation timeline and side-by-side artifact preview
 * frame used by both sidebar chat and standalone `/chat`.
 */
export function ConversationFeed({
  store,
  host,
  pageBridge,
  independentMode = false,
  docDisplayConfig,
  peekViewService,
  notificationService,
  onOpenDoc,
  composer,
  showClearAction = true,
}: ConversationFeedProps) {
  const t = useI18n();
  const messages = useSignalValue(store.messages$);
  const status = useSignalValue(store.status$);
  const error = useSignalValue(store.error$);
  const session = useSignalValue(store.session$);
  const loadingSession = useSignalValue(store.loadingSession$);

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [showScrollDown, setShowScrollDown] = useState(false);
  const [activePreview, setActivePreview] = useState<{
    ownerId: string;
    data: ArtifactPreviewPayload;
  } | null>(null);

  const previewController = useMemo<ChatPreviewController>(
    () => ({
      openPreview: (ownerId, data) => setActivePreview({ ownerId, data }),
      closePreview: (ownerId) =>
        setActivePreview((cur) => (cur?.ownerId === ownerId ? null : cur)),
      isOwnerOpen: (ownerId) => activePreview?.ownerId === ownerId,
    }),
    [activePreview?.ownerId],
  );

  const scrollToBottom = useCallback(() => {
    const el = viewportRef.current;
    if (el) el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
  }, []);

  useEffect(() => {
    if (status === "transmitting" || status === "loading") scrollToBottom();
  }, [messages.length, scrollToBottom, status]);

  const handleScroll = useCallback(() => {
    const el = viewportRef.current;
    if (!el) return;
    setShowScrollDown(el.scrollHeight - el.scrollTop - el.clientHeight > 120);
  }, []);

  const previewNode = activePreview ? (
    <Box h="100%">
      <Card withBorder padding="sm">
        <Stack h="100%" mih={0} gap="xs">
          <Group justify="space-between" wrap="nowrap">
            <Group gap="xs" align="center" wrap="nowrap">
              {activePreview.data.icon}
              <MyoxusText typographySlot="body-small">
                {activePreview.data.title}
              </MyoxusText>
            </Group>
            <Group gap="xs" align="center" wrap="nowrap">
              {activePreview.data.controls}
              <IconButton
                size="small"
                aria-label={t[
                  "com.myoxus.workspace-content-operation.action.close"
                ]()}
                onClick={() => setActivePreview(null)}
              >
                <CloseIcon />
              </IconButton>
            </Group>
          </Group>
          <Scrollable.Viewport fill scrollbars="y">
            {activePreview.data.content}
          </Scrollable.Viewport>
        </Stack>
      </Card>
    </Box>
  ) : null;

  return (
    <ChatPreviewContext.Provider value={previewController}>
      <ChatConversationLayout
        independent={independentMode}
        open={Boolean(activePreview)}
        preview={previewNode}
      >
        <Scrollable.Viewport
          fill
          scrollbars="y"
          ref={viewportRef}
          onScroll={handleScroll}
        >
          <Box p="sm">
            <ChatConversation
              loading={loadingSession}
              empty={messages.length === 0}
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
                    sessionId={session?.sessionId}
                    host={host}
                    pageBridge={pageBridge}
                    independentMode={independentMode}
                    docDisplayConfig={docDisplayConfig}
                    peekViewService={peekViewService}
                    notificationService={notificationService}
                    onOpenDoc={onOpenDoc}
                    retry={
                      isLast
                        ? () => void store.retryLastTurn(msg.id)
                        : undefined
                    }
                  />
                );
              })}
              {showClearAction &&
              messages.length > 0 &&
              status !== "loading" &&
              status !== "transmitting" ? (
                <Group justify="flex-end" align="center">
                  <Button
                    variant="plain"
                    prefix={<DeleteIcon />}
                    data-testid="chat-panel-clear"
                    onClick={() => void store.clearActiveHistory()}
                  >
                    {t["Delete"]()}
                  </Button>
                </Group>
              ) : null}
            </ChatConversation>
          </Box>
        </Scrollable.Viewport>
        {showScrollDown ? (
          <ChatScrollToLatest onClick={scrollToBottom} />
        ) : null}
        <Stack gap="xs" p="sm">
          {composer}
          <ChatDisclaimer>
            {t["com.myoxus.ai.chat-panel.disclaimer"]()}
          </ChatDisclaimer>
        </Stack>
      </ChatConversationLayout>
    </ChatPreviewContext.Provider>
  );
}
