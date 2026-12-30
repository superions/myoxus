import { useEnableAI } from "@myoxus/core/components/hooks/myoxus/use-enable-ai";
import { AIProvider } from "@myoxus/core/editor/ai/engine/runtime";
import type { AIChatParams } from "@myoxus/core/editor/ai/engine/types";
import type { MyoxusEditorContainer } from "@myoxus/core/editor/virgultum/doc-editor";
import {
  ViewContextSurface,
  ViewService,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { AiIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import { lazy, Suspense, useEffect } from "react";

const EditorChatPanel = lazy(async () => ({
  default: (await import("@myoxus/core/editor/ai/conversation"))
    .SidebarChatHost,
}));

const DOCUMENT_VIEW_FAMILIES = [
  "document-page",
  "document-edgeless",
  "journal",
] as const;

/**
 * Owns the complete document-chat integration: capability gating, external
 * open requests, stable Workbench registration and the chat panel lifecycle.
 */
export function AiChatSidecard({
  editor,
}: {
  editor: MyoxusEditorContainer | null;
}) {
  const enabled = useEnableAI();
  const view = useService(ViewService).view;
  const workbench = useService(WorkbenchService).workbench;
  const t = useI18n();

  useEffect(() => {
    if (!enabled) {
      return;
    }
    const openChat = (params: AIChatParams | null) => {
      if (!params) {
        return;
      }
      const targetDocId = params.host?.store.id;
      const activeDocId = editor?.doc.id;
      if (targetDocId && activeDocId && targetDocId !== activeDocId) {
        return;
      }
      // Preserve explicitly attached sibling tools if KI-Chat is already visible
      // in an open context panel; otherwise open KI-Chat exclusively.
      if (
        workbench.contextPanelOpen$.value &&
        view.toolLayout$.value.visibleToolIds.includes("chat")
      ) {
        view.showTool("chat");
      } else {
        view.showExclusiveTool("chat");
      }
    };
    const subscriptions = [
      AIProvider.slots.requestOpenWithChat.subscribe(openChat),
      AIProvider.slots.requestSendWithChat.subscribe(openChat),
    ];
    return () => {
      for (const subscription of subscriptions) {
        subscription.unsubscribe();
      }
    };
  }, [editor?.doc.id, enabled, view, workbench]);

  if (!enabled) {
    return null;
  }

  return (
    <ViewContextSurface
      surfaceId="chat"
      order={70}
      label={t["com.myoxus.sidebar.tab.chat"]()}
      tooltip={t["com.myoxus.sidebar.tab.chat.tooltip"]()}
      icon={<AiIcon />}
      viewFamilies={DOCUMENT_VIEW_FAMILIES}
      retainBodyWhenCollapsed
      boundedBody
    >
      <Suspense>
        <EditorChatPanel editor={editor} />
      </Suspense>
    </ViewContextSurface>
  );
}
