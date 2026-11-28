// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { Signal } from "@preact/signals-core";
import { insertLinkedNode } from "@virgultum/content/inlines";
import { StoreExtensionManagerIdentifier } from "@virgultum/core/extensions";
import { IS_MOBILE } from "@virgultum/core/primitives/env";
import {
  ConfigExtensionFactory,
  type BlockStdScope,
  type EditorHost,
} from "@virgultum/core/runtime";
import type { InlineRange } from "@virgultum/core/runtime/inline";
import {
  DocEmbedProvider,
  DocModeProvider,
  EditorChromeHostIdentifier,
  EditorI18nProvider,
  TelemetryProvider,
  editorMessage,
  resolveEditorMessage,
  type EditorDocumentPickerItem,
} from "@virgultum/core/services";
import type { MyoxusInlineEditor } from "@virgultum/core/types";
import {
  createDefaultDoc,
  editorToast,
  isFuzzyMatch,
} from "@virgultum/core/utils";

export const MYOXUS_LINKED_DOC_WIDGET = "myoxus-linked-doc-widget";
export type MaybeSignal<T> = T | Signal<T>;
export type LinkedMenuAction = () => Promise<void> | void;

export interface LinkedMenuItem extends Omit<EditorDocumentPickerItem, "id"> {
  key: string;
  action: LinkedMenuAction;
}

export interface LinkedMenuGroup {
  name: string;
  items: MaybeSignal<LinkedMenuItem[]>;
  emptyMessage?: string;
  maxDisplay?: number;
  overflowText?: MaybeSignal<string>;
  loading?: MaybeSignal<boolean>;
  hidden?: MaybeSignal<boolean>;
}

export interface LinkedDocViewExtensionOptions {
  triggerKeys?: [string, ...string[]];
  convertTriggerKey?: boolean;
  ignoreBlockTypes?: string[];
  ignoreSelector?: string;
  getMenus?: (
    q: string,
    abort: () => void,
    host: EditorHost,
    ed: MyoxusInlineEditor,
    sig: AbortSignal,
    key?: string,
  ) => Promise<LinkedMenuGroup[]> | LinkedMenuGroup[];
  autoFocusedItemKey?: (
    groups: LinkedMenuGroup[],
    q: string,
    activeKey: string | null,
    host: EditorHost,
    ed: MyoxusInlineEditor,
  ) => string | null;
  mobile?: {
    scrollContainer?: string | HTMLElement | Window;
    scrollTopOffset?: number | (() => number);
  };
}

export type LinkedWidgetConfig = Required<
  Omit<LinkedDocViewExtensionOptions, "autoFocusedItemKey">
> &
  Pick<LinkedDocViewExtensionOptions, "autoFocusedItemKey">;

export interface LinkedDocContext {
  std: BlockStdScope;
  inlineEditor: MyoxusInlineEditor;
  startRange: InlineRange;
  triggerKey: string;
  config: LinkedWidgetConfig;
  close: () => void;
}

export interface DocumentLinkSource {
  readonly id: string;
  readonly build: (
    query: string,
    dismiss: () => void,
    host: EditorHost,
    inlineEditor: MyoxusInlineEditor,
  ) => LinkedMenuGroup;
}

export const LinkedWidgetConfigExtension = ConfigExtensionFactory<
  Partial<LinkedWidgetConfig>
>("myoxus:widget-linked-doc");

/** Unwraps either a plain value or a reactive Preact Signal. */
export const resolveSignal = <T>(v: MaybeSignal<T>): T =>
  v instanceof Signal ? v.value : v;

const clipTitle = (q: string): string => {
  const s = q || "Untitled";
  return s.length > 8 ? `${s.slice(0, 8)}..` : s;
};

const emitTelemetry = (host: EditorHost, created: boolean): void => {
  const t = host.std.getOptional(TelemetryProvider);
  if (!t) return;
  const control = created ? ("new doc" as const) : ("linked doc" as const);
  const meta = { control, module: "inline @" as const, type: "doc" as const };
  t.track("LinkedDocCreated", {
    ...meta,
    other: created ? "new doc" : "existing doc",
  });
  if (created) t.track("DocCreated", meta);
};

async function openImportFlow(
  host: EditorHost,
  inlineEditor: MyoxusInlineEditor,
) {
  const { showImportModal } = await import("../../interchange/index.js");
  if (!host.isConnected) return;
  const { store, std } = host;
  const i18n = std.getOptional(EditorI18nProvider) ?? undefined;
  showImportModal({
    chrome: std.get(EditorChromeHostIdentifier),
    collection: store.workspace,
    schema: store.schema,
    extensions: std.get(StoreExtensionManagerIdentifier).get("store"),
    access: std.getOptional(DocEmbedProvider) ?? undefined,
    i18n,
    onFail: (reason: string) => editorToast(host, reason),
    onSuccess: (ids: string[], summary: { importedCount: number }) => {
      const m = editorMessage(
        "com.myoxus.editor.import.success",
        "Successfully imported {{count}} documents.",
        { count: summary.importedCount },
      );
      editorToast(host, resolveEditorMessage(m, i18n));
      for (const docId of ids) insertLinkedNode({ inlineEditor, docId });
    },
  });
}

const existingDocsSource: DocumentLinkSource = {
  id: "existing-workspace-docs",
  build(query, dismiss, host, inlineEditor) {
    const modes = host.std.get(DocModeProvider);
    const docs = host.store.workspace.meta.docMetas.filter(
      (m) => m.id !== host.store.id && isFuzzyMatch(m.title, query),
    );
    return {
      name: "Link to Doc",
      maxDisplay: 6,
      overflowText: `${docs.length - 6} more docs`,
      items: docs.map((m) => ({
        key: m.id,
        name: m.title || "Untitled",
        icon:
          modes.getPrimaryMode(m.id) === "edgeless"
            ? "EdgelessIcon"
            : "LinkIcon",
        action: () => {
          dismiss();
          insertLinkedNode({ inlineEditor, docId: m.id });
          emitTelemetry(host, false);
        },
      })),
    };
  },
};

const createDocSource: DocumentLinkSource = {
  id: "create-workspace-doc",
  build(query, dismiss, host, inlineEditor) {
    const items: LinkedMenuItem[] = [
      {
        key: "create",
        name: `Create "${clipTitle(query)}" doc`,
        icon: "NewXxxPageIcon",
        action: () => {
          dismiss();
          const doc = createDefaultDoc(host.store.workspace, { title: query });
          insertLinkedNode({ inlineEditor, docId: doc.id });
          emitTelemetry(host, true);
        },
      },
    ];
    if (!IS_MOBILE) {
      items.push({
        key: "import",
        name: "Import",
        icon: "ImportIcon",
        action: async () => {
          dismiss();
          await openImportFlow(host, inlineEditor);
        },
      });
    }
    return { name: "New Doc", items };
  },
};

export const DEFAULT_DOCUMENT_LINK_SOURCES: readonly DocumentLinkSource[] = [
  existingDocsSource,
  createDocSource,
];
export const createLinkedDocMenuGroup = existingDocsSource.build;
export const createNewDocMenuGroup = createDocSource.build;
export const getMenus = (
  q: string,
  abort: () => void,
  host: EditorHost,
  ed: MyoxusInlineEditor,
): Promise<LinkedMenuGroup[]> =>
  Promise.resolve(
    DEFAULT_DOCUMENT_LINK_SOURCES.map((s) => s.build(q, abort, host, ed)),
  );
export const LinkedWidgetUtils = { createNewDocMenuGroup, insertLinkedNode };
