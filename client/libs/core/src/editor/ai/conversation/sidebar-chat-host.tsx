// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { MyoxusEditorContainer } from "@myoxus/core/editor/virgultum/doc-editor";
import { createPageAiBridge } from "@myoxus/core/editor/virgultum/doc-editor/page-ai-bridge";
import { EditorService } from "@myoxus/core/modules/editor";
import { ServerService } from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { useService, useServiceOptional } from "@myoxus/infra";
import { Group, MyoxusLoader, Stack } from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef } from "react";

import { AIProvider } from "../engine";
import {
  ConversationHostSurface,
  ConversationHostToolbar,
  useConversationHostBundle,
} from "./conversation-host-surface";

export interface SidebarChatHostProps {
  editor: MyoxusEditorContainer | null;
  onLoad?: ((component: HTMLElement) => void) | null;
}

/** Right-sidebar document chat host backed by `ConversationHostSurface`. */
export function SidebarChatHost({ editor, onLoad }: SidebarChatHostProps) {
  const workbench = useService(WorkbenchService).workbench;
  const activeEditor = useServiceOptional(EditorService)?.editor;
  const serverService = useServiceOptional(ServerService);

  const rootRef = useRef<HTMLDivElement | null>(null);
  const notifiedRef = useRef(false);

  const doc = editor?.doc ?? activeEditor?.doc.virgultumDoc;
  const host = editor?.host ?? null;
  const workspaceId = doc?.workspace.id ?? "";
  const docId = doc?.id;
  const getHost = useCallback(() => host, [host]);

  const bundle = useConversationHostBundle({
    workspaceId,
    docId,
    independentMode: false,
    getHost,
  });

  const openDocument = useCallback(
    (targetDocId: string, sid?: string) => {
      const query = sid ? `?sessionId=${encodeURIComponent(sid)}` : "";
      workbench.open(`/${targetDocId}${query}`);
    },
    [workbench],
  );

  const pageBridge = useMemo(
    () =>
      doc && !host
        ? createPageAiBridge({
            store: doc,
            getSelectedBlockIds: () => activeEditor?.selectedPageBlocks() ?? [],
            getActiveBlockId: () =>
              activeEditor?.pageSelection?.focus.id ?? null,
            notificationService: bundle.notificationService,
            peekViewService: bundle.peekViewService,
            serverBaseUrl: serverService?.server.baseUrl ?? "",
            openDoc: (id) => openDocument(id),
          })
        : null,
    [
      activeEditor,
      bundle.notificationService,
      bundle.peekViewService,
      doc,
      host,
      openDocument,
      serverService,
    ],
  );

  useEffect(() => {
    if (!notifiedRef.current && rootRef.current && onLoad) {
      notifiedRef.current = true;
      onLoad(rootRef.current);
    }
  }, [onLoad]);

  useEffect(() => {
    const store = bundle.store;
    if (!store) return;
    let active = true;
    const applyCtx = (
      ctx?: { quote?: string; markdown?: string; images?: File[] } | null,
      sourceDocId?: string,
    ) => {
      if (ctx?.quote?.trim() || ctx?.markdown?.trim()) {
        store.setSelectionContext(
          ctx.quote ?? ctx.markdown ?? "",
          ctx.markdown ?? ctx.quote,
          sourceDocId ?? store.docId,
        );
      }
      if (ctx?.images?.length) store.addImages(ctx.images);
    };
    const matchesDoc = (req: {
      docId?: string;
      host?: { store?: { id?: string } } | null;
    }) => {
      const targetDocId = req.docId ?? req.host?.store?.id;
      return !targetDocId || !store.docId || targetDocId === store.docId;
    };
    const subOpen = AIProvider.slots.requestOpenWithChat.subscribe((req) => {
      if (!req || !matchesDoc(req)) return;
      // Consume immediately so navigating to another doc never replays stale open requests.
      AIProvider.slots.requestOpenWithChat.next(null);
      const targetDocId = req.docId ?? req.host?.store?.id ?? store.docId;
      const hasSelection = Boolean(
        req.context?.quote?.trim() || req.context?.markdown?.trim(),
      );
      applyCtx(req.context, targetDocId);
      if (req.autoSelect && !hasSelection && store.docId) {
        void store.addChip({ docId: store.docId, state: "processing" });
      }
      if (req.input) {
        if (req.fromAnswer) {
          store.setSelectionContext(req.input, req.input, targetDocId);
        } else {
          store.setPendingDraft(req.input);
        }
      }
    });
    const subSend = AIProvider.slots.requestSendWithChat.subscribe((req) => {
      if (!req || !matchesDoc(req)) return;
      // Consume immediately so remounts/navigation never re-send old prompts.
      AIProvider.slots.requestSendWithChat.next(null);
      applyCtx(req.context, req.docId ?? req.host?.store?.id);
      const startThreadVersion = store.threadVersion;
      let acknowledged = false;
      void store
        .sendPrompt(req.input, {
          onAck: () => {
            acknowledged = true;
          },
        })
        .catch(() => false)
        .then((sent) => {
          if (
            active &&
            !sent &&
            !acknowledged &&
            store.threadVersion === startThreadVersion &&
            req.input.trim()
          ) {
            store.setPendingDraft(req.input);
          }
        });
    });
    return () => {
      active = false;
      subOpen.unsubscribe();
      subSend.unsubscribe();
    };
  }, [bundle.store]);

  const expandToWorkspaceChat = useCallback(() => {
    const params = new URLSearchParams();
    const sid = bundle.store?.session$.value?.sessionId;
    if (sid) params.set("sessionId", sid);
    if (docId) params.set("fromDocId", docId);
    const mode = new URLSearchParams(workbench.location$.value.search).get(
      "mode",
    );
    if (mode === "edgeless") params.set("fromMode", "edgeless");
    const suffix = params.toString() ? `?${params.toString()}` : "";
    workbench.open(`/chat${suffix}`, { at: "active" });
    workbench.closeContextPanel();
  }, [bundle.store, docId, workbench]);

  if (!bundle.store) {
    return (
      <Stack align="center" justify="center" h="100%" p="md">
        <MyoxusLoader />
      </Stack>
    );
  }

  return (
    <Stack
      ref={rootRef}
      flex="1 1 auto"
      h="100%"
      mih={0}
      gap={0}
      style={{ overflow: "hidden" }}
      data-myoxus-ui-role="sidebar-chat-host"
    >
      <Group justify="flex-end" p="xs" flex="0 0 auto">
        <ConversationHostToolbar
          bundle={bundle}
          onExpand={expandToWorkspaceChat}
          onOpenDoc={openDocument}
        />
      </Group>
      <ConversationHostSurface
        bundle={bundle}
        host={host}
        pageBridge={pageBridge}
        independentMode={false}
        alertMargin="xs"
        onOpenDoc={(id) => openDocument(id)}
      />
    </Stack>
  );
}

export { SidebarChatHost as EditorChatPanel };
