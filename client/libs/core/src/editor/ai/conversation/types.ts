// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { useAIChatConfig } from "@myoxus/core/components/hooks/myoxus/use-ai-chat-config";
import type { MyoxusIconExportName } from "@myoxus/icons/names";
import type { Signal } from "@preact/signals-core";
import type { DocMode } from "@virgultum/editor/model";
import type { Chain, EditorHost, InitCommandCtx } from "@virgultum/editor/std";
import type { ReactNode } from "react";
import { z } from "zod";

import type { AIError } from "../engine";

export const MAX_CHAT_IMAGE_COUNT = 8;
export const MAX_DOC_CONTEXT_TOKENS = 128_000;

const reqStr = () => z.string();
const optStr = () => z.string().optional();
const optStrArr = () => z.array(z.string()).optional();

export const CopilotGeneratedFileSchema = z.object({
  id: reqStr(),
  fileName: reqStr(),
  mimeType: reqStr(),
  sizeBytes: z.number(),
  format: reqStr(),
  downloadUrl: reqStr(),
});
export type CopilotGeneratedFile = z.infer<typeof CopilotGeneratedFileSchema>;

const toolArgs = z.record(z.string(), z.any());

export const StreamObjectSchema = z.discriminatedUnion("type", [
  z.object({ type: z.literal("text-delta"), textDelta: reqStr() }),
  z.object({ type: z.literal("reasoning"), textDelta: reqStr() }),
  z.object({
    type: z.literal("tool-call"),
    toolCallId: reqStr(),
    toolName: reqStr(),
    args: toolArgs,
  }),
  z.object({
    type: z.literal("tool-result"),
    toolCallId: reqStr(),
    toolName: reqStr(),
    args: toolArgs,
    result: z.any().optional(),
  }),
]);
export type StreamObject = z.infer<typeof StreamObjectSchema>;

const baseMessageFields = {
  id: reqStr(),
  content: reqStr(),
  role: z.enum(["user", "assistant"]),
  createdAt: reqStr(),
};

const optionalMessageFields = {
  params: z.any().optional(),
  streamObjects: z.array(StreamObjectSchema).optional(),
  attachments: optStrArr(),
  generatedFiles: z.array(CopilotGeneratedFileSchema).optional(),
  userId: optStr(),
  userName: optStr(),
  avatarUrl: optStr(),
};

const ChatEntrySchema = z.object({
  ...baseMessageFields,
  ...optionalMessageFields,
});

export const ChatMessagesSchema = z.array(ChatEntrySchema);
export type ChatMessage = z.infer<typeof ChatEntrySchema>;
export type HistoryMessage = ChatMessage;
export type MessageRole = ChatMessage["role"];
export type ChatStatus =
  "idle" | "loading" | "transmitting" | "success" | "error";

export type MessageUserInfo = Partial<
  Record<"userId" | "userName" | "avatarUrl", string>
>;

export function isChatMessage(entry: HistoryMessage): entry is ChatMessage {
  return entry.role === "user" || entry.role === "assistant";
}

export type ToolError = { type: "error" } & Record<"name" | "message", string>;
export type ChipState = "candidate" | "processing" | "finished" | "failed";

type ChipMeta = {
  state: ChipState;
  tooltip?: string | null;
  createdAt?: number | null;
};

export type DocChip = ChipMeta & {
  docId: string;
  markdown?: Signal<string> | null;
  tokenCount?: number | null;
};
export type FileChip = ChipMeta & {
  file: File;
  fileId?: string | null;
  blobId?: string | null;
};
export type TagChip = ChipMeta & { tagId: string };
export type CollectionChip = ChipMeta & { collectionId: string };
export type AttachmentChip = ChipMeta & { sourceId: string; name: string };
export type SelectedContextChip = ChipMeta & {
  uuid: string;
} & Record<"snapshot" | "combinedElementsMarkdown" | "html", string | null>;

export type ChatChip =
  | DocChip
  | FileChip
  | TagChip
  | CollectionChip
  | AttachmentChip
  | SelectedContextChip;

const hasKey = <K extends string>(
  chip: ChatChip,
  key: K,
): chip is Extract<ChatChip, Record<K, unknown>> => key in chip;

export const isDocChip = (c: ChatChip): c is DocChip => hasKey(c, "docId");
export const isFileChip = (c: ChatChip): c is FileChip => hasKey(c, "file");
export const isTagChip = (c: ChatChip): c is TagChip => hasKey(c, "tagId");
export const isCollectionChip = (c: ChatChip): c is CollectionChip =>
  hasKey(c, "collectionId");
export const isAttachmentChip = (c: ChatChip): c is AttachmentChip =>
  hasKey(c, "sourceId");
export const isSelectedContextChip = (c: ChatChip): c is SelectedContextChip =>
  hasKey(c, "uuid");

export function getChipIdentity(chip: ChatChip): string {
  if (isDocChip(chip)) return `doc:${chip.docId}`;
  if (isFileChip(chip)) return `file:${chip.fileId ?? chip.file.name}`;
  if (isTagChip(chip)) return `tag:${chip.tagId}`;
  if (isCollectionChip(chip)) return `col:${chip.collectionId}`;
  if (isAttachmentChip(chip)) return `att:${chip.sourceId}`;
  return `sel:${chip.uuid}`;
}

export function estimateTokenCount(text: string): number {
  const trimmed = text.trim();
  return trimmed ? Math.ceil(trimmed.length / 4) : 0;
}

export function getChipTooltip(
  state: ChipState,
  title: string,
  tooltip?: string | null,
): string {
  if (state === "failed" && tooltip) return tooltip;
  return tooltip?.trim() || title;
}

type ConfigBundle = ReturnType<typeof useAIChatConfig>;
export type DocDisplayConfig = ConfigBundle["docDisplayConfig"];
export type SearchMenuConfig = ConfigBundle["searchMenuConfig"];
export type AIReasoningConfig = Pick<
  ConfigBundle["reasoningConfig"],
  "enabled" | "setEnabled"
> &
  Partial<Pick<ConfigBundle["reasoningConfig"], "level" | "setLevel">>;

type ContextTextFields = Record<"quote" | "markdown", string>;
type ContextNullableFields = Record<
  "snapshot" | "combinedElementsMarkdown" | "html",
  string | null
>;
type ContextRuntimeFields = {
  readonly messages: HistoryMessage[];
  readonly status: ChatStatus;
  readonly retrievalAvailable?: boolean;
  readonly error: AIError | null;
  readonly images: File[];
  readonly attachments: Array<Record<"sourceId" | "name", string>>;
  readonly docs: string[];
  readonly abortController: AbortController | null;
};

export type ChatContextValue = ContextTextFields &
  ContextNullableFields &
  ContextRuntimeFields;

type HostCallback = (host: EditorHost) => void;
type VisibilityPredicate = (
  chain: Chain<InitCommandCtx>,
  mode: DocMode,
  host: EditorHost,
) => boolean;

export type AISubItemConfig = {
  type: string;
  testId?: string;
  iconName?: MyoxusIconExportName;
  handler?: HostCallback;
  subItem?: AISubItemConfig[];
};

export type AIItemConfig = Record<"name" | "testId", string> & {
  icon?: MyoxusIconExportName | ReactNode;
  iconName?: MyoxusIconExportName;
  showWhen?: VisibilityPredicate;
  subItem?: AISubItemConfig[];
  subItemOffset?: [number, number];
  handler?: HostCallback;
  beta?: boolean;
};

export type AIItemGroupConfig = Partial<Record<"name" | "testId", string>> & {
  items: AIItemConfig[];
};
