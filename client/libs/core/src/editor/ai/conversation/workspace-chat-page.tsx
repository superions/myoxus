// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useEnableAI } from "@myoxus/core/components/hooks/myoxus/use-enable-ai";
import {
  RouteLogic,
  useNavigateHelper,
} from "@myoxus/core/components/hooks/use-navigate-helper";
import { WorkbenchToolsHeaderMenuButton } from "@myoxus/core/components/workbench-tools-menu";
import { WorkbenchRouteStatus } from "@myoxus/core/desktop/pages/404";
import { getViewManager } from "@myoxus/core/editor/manager/view";
import {
  EventSourceService,
  FetchService,
  GraphQLService,
} from "@myoxus/core/modules/server";
import {
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { AiIcon, ArrowLeftIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import {
  Button,
  DialogFooterActions,
  Group,
  IconButton,
  Stack,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitle,
} from "@myoxus/ui-facade";
import { BlockStdScope } from "@virgultum/editor/std";
import type { Workspace } from "@virgultum/editor/store";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { CopilotClient } from "../engine";
import {
  ConversationHostSurface,
  ConversationHostToolbar,
  useConversationHostBundle,
} from "./conversation-host-surface";

function createEditorStdScope(collection: Workspace): BlockStdScope | null {
  collection.meta.initialize();
  const firstStore = collection.docs.values().next().value?.getStore();
  if (!firstStore) return null;
  const scope = new BlockStdScope({
    store: firstStore,
    extensions: [...getViewManager().config.init().value.get("page")],
  });
  scope.render();
  return scope;
}

/** Standalone `/chat` route shell backed by `ConversationHostSurface`. */
export function WorkspaceChatPage() {
  const i18n = useI18n();
  const workbench = useService(WorkbenchService).workbench;
  const workspace = useService(WorkspaceService).workspace;
  const graphql = useService(GraphQLService);
  const fetcher = useService(FetchService);
  const sse = useService(EventSourceService);
  const nav = useNavigateHelper();

  const initialNavRef = useRef(
    new URLSearchParams(workbench.location$.value.search),
  );
  const returnDocId = initialNavRef.current.get("fromDocId");
  const returnMode = initialNavRef.current.get("fromMode");

  const client = useMemo(
    () => new CopilotClient(graphql.gql, sse.eventSource, fetcher.fetch),
    [fetcher.fetch, graphql.gql, sse.eventSource],
  );
  const [editorScope, setEditorScope] = useState<BlockStdScope | null>(null);
  const editorScopeRef = useRef<BlockStdScope | null>(null);
  useEffect(() => {
    const scope = createEditorStdScope(workspace.docCollection);
    editorScopeRef.current = scope;
    setEditorScope(scope);
    return () => {
      if (editorScopeRef.current === scope) {
        editorScopeRef.current = null;
      }
      setEditorScope((prev) => (prev === scope ? null : prev));
      if (scope) {
        scope.host?.remove();
        scope.unmount();
      }
    };
  }, [workspace]);
  const getHost = useCallback(() => editorScopeRef.current?.host, []);

  const bundle = useConversationHostBundle({
    workspaceId: workspace.id,
    independentMode: true,
    client,
    getHost,
  });

  const navigateDoc = useCallback(
    (docId: string, sid?: string) => {
      if (sid) {
        workbench.open(`/${docId}?sessionId=${encodeURIComponent(sid)}`, {
          at: "active",
        });
        return;
      }
      nav.jumpToPageBlock(workspace.id, docId);
    },
    [nav, workbench, workspace.id],
  );

  const returnToDocument = useCallback(() => {
    if (!returnDocId) return;
    const query = new URLSearchParams();
    const sid = bundle.store?.session$.value?.sessionId;
    if (sid) query.set("sessionId", sid);
    if (returnMode === "edgeless") query.set("mode", "edgeless");
    const suffix = query.toString() ? `?${query.toString()}` : "";
    workbench.open(`/${encodeURIComponent(returnDocId)}${suffix}`, {
      at: "active",
    });
    workbench.openContextPanel();
  }, [bundle.store, returnDocId, returnMode, workbench]);

  return (
    <>
      <ViewTitle title={i18n["com.myoxus.sidebar.tab.chat"]()} />
      <ViewIcon icon="ai" />
      <ViewHeader>
        <WorkbenchHeaderFrame
          data-myoxus-ui-role="workspace-chat-page-header"
          left={
            returnDocId ? (
              <IconButton
                size="small"
                data-testid="chat-return-document"
                aria-label={i18n["com.myoxus.history.back-to-page"]()}
                tooltip={
                  bundle.docDisplayConfig.getTitle(returnDocId) ||
                  i18n["com.myoxus.history.back-to-page"]()
                }
                onClick={returnToDocument}
              >
                <ArrowLeftIcon />
              </IconButton>
            ) : undefined
          }
          title={
            <WorkbenchHeaderTitle>
              {i18n["com.myoxus.sidebar.tab.chat"]()}
            </WorkbenchHeaderTitle>
          }
          right={
            <Group gap="xs" align="center" wrap="nowrap">
              <ConversationHostToolbar
                bundle={bundle}
                onOpenDoc={navigateDoc}
              />
              <WorkbenchToolsHeaderMenuButton />
            </Group>
          }
        />
      </ViewHeader>
      <ViewBody viewportBounded>
        <Stack
          w="100%"
          h="100%"
          mih={0}
          flex={1}
          gap={0}
          data-testid="workspace-chat-page"
        >
          <ConversationHostSurface
            bundle={bundle}
            host={editorScope?.host}
            independentMode
            alertMargin="sm"
            onOpenDoc={(id) => navigateDoc(id)}
          />
        </Stack>
      </ViewBody>
    </>
  );
}

/** Route gate displaying an access-denied screen whenever workspace AI is disabled. */
export function WorkspaceChatAvailabilityGate({
  available,
  children,
}: {
  available: boolean;
  children: ReactNode;
}) {
  const i18n = useI18n();
  const { jumpToIndex } = useNavigateHelper();
  if (available) return children;
  return (
    <WorkbenchRouteStatus
      icon={<AiIcon />}
      viewIcon="ai"
      status="access-denied"
      title={i18n["com.myoxus.workspace.chat.unavailable.title"]()}
      description={i18n["com.myoxus.workspace.chat.unavailable.description"]()}
      actions={
        <DialogFooterActions>
          <Button onClick={() => jumpToIndex(RouteLogic.REPLACE)}>
            {i18n["com.myoxus.notFoundPage.backButton"]()}
          </Button>
        </DialogFooterActions>
      }
    />
  );
}

/** React Router lazy route entrypoint for `/chat`. */
export function Component() {
  const enabled = useEnableAI();
  const id = useService(WorkspaceService).workspace.id;
  return (
    <WorkspaceChatAvailabilityGate available={enabled}>
      <WorkspaceChatPage key={id} />
    </WorkspaceChatAvailabilityGate>
  );
}
