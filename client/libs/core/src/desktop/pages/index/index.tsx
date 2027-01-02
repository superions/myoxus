import { DesktopApiService } from "@myoxus/core/modules/desktop-api";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import {
  DefaultServerService,
  FetchService,
} from "@myoxus/core/modules/server";
import { WorkspacesService } from "@myoxus/core/modules/workspace";
import { canUseLocalWorkspaces } from "@myoxus/core/modules/workspace/local-workspace-capability";
import { workbenchRoutes } from "@myoxus/core/desktop/workbench-router";
import {
  buildShowcaseWorkspace,
  createFirstAppData,
} from "@myoxus/core/utils/first-app-data";
import { ServerFeature } from "@myoxus/graphql";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { Center } from "@myoxus/ui-facade";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  matchPath,
  useLocation,
  useNavigate,
  useSearchParams,
} from "react-router";

import {
  RouteLogic,
  useNavigateHelper,
} from "../../../components/hooks/use-navigate-helper";
import { WorkspaceNavigator } from "../../../components/workspace-selector";
import { AuthService } from "../../../modules/server";
import { AppContainer } from "../../components/app-container";
import { selectDefaultWorkspace } from "./model";
import { consumeWorkspaceRedirectCookie } from "./redirect-cookie";

function matchWorkspaceDetailDocRoute(
  target: string,
): { workspaceId: string; docId: string } | null {
  try {
    const pathname = new URL(target, "https://myoxus.local").pathname;
    const match = matchPath("/workspace/:workspaceId/:docId", pathname);
    if (
      match?.params.workspaceId &&
      match.params.docId &&
      workbenchRoutes.find((route) =>
        matchPath(route.path, `/${match.params.docId}`),
      )?.path === "/:pageId"
    ) {
      return {
        workspaceId: match.params.workspaceId,
        docId: match.params.docId,
      };
    }
  } catch {
    // Malformed redirect target falls back to sign-in.
  }
  return null;
}

export function Component({
  defaultIndexRoute = "home",
  children,
  fallback,
}: {
  defaultIndexRoute?: string;
  children?: ReactNode;
  fallback?: ReactNode;
}) {
  const [navigating, setNavigating] = useState(true);
  const [creating, setCreating] = useState(false);
  const [workspaceSelectorOpen, setWorkspaceSelectorOpen] = useState(true);

  const authService = useService(AuthService);
  const dialogs = useLiveData(useService(GlobalDialogService).dialogs$);
  const defaultServerService = useService(DefaultServerService);
  const workspacesService = useService(WorkspacesService);
  const desktopApi = useServiceOptional(DesktopApiService);

  const loggedIn = useLiveData(
    authService.session.status$.map((status) => status === "authenticated"),
  );
  const enableLocalWorkspace =
    useLiveData(
      defaultServerService.server.config$.selector(
        (config) =>
          canUseLocalWorkspaces() &&
          (config.features.includes(ServerFeature.LocalWorkspace) ||
            BUILD_CONFIG.isNative),
      ),
    ) ?? canUseLocalWorkspaces();

  const list = useLiveData(workspacesService.list.workspaces$);
  const listIsLoading = useLiveData(workspacesService.list.isRevalidating$);

  const { openPage, jumpToPage, jumpToSignIn } = useNavigateHelper();
  const location = useLocation();
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();

  const createOnceRef = useRef(false);
  const consumedRedirectRef = useRef<string | null>(null);

  const createCloudWorkspace = useCallback(() => {
    if (createOnceRef.current) {
      return;
    }
    createOnceRef.current = true;
    buildShowcaseWorkspace(
      workspacesService,
      defaultServerService.server.id,
      defaultServerService.server.config$.value.serverName,
    )
      .then(({ meta, defaultDocId }) => {
        if (defaultDocId) {
          jumpToPage(meta.id, defaultDocId);
        } else {
          openPage(meta.id, defaultIndexRoute);
        }
      })
      .catch((error) =>
        console.error("Failed to create cloud workspace", error),
      );
  }, [
    defaultIndexRoute,
    defaultServerService,
    jumpToPage,
    openPage,
    workspacesService,
  ]);

  useLayoutEffect(() => {
    if (!navigating) {
      return undefined;
    }

    // Consume the one-shot nginx redirect cookie before async list revalidation
    // can race against its lifetime, keeping the parsed path in a ref.
    const redirectedPath =
      consumedRedirectRef.current ?? consumeWorkspaceRedirectCookie();
    consumedRedirectRef.current = redirectedPath;
    const redirectedTarget =
      redirectedPath && location.hash && !redirectedPath.includes("#")
        ? `${redirectedPath}${location.hash}`
        : redirectedPath;

    if (listIsLoading) {
      return undefined;
    }

    if (!enableLocalWorkspace && !loggedIn) {
      const publicDocCandidate = redirectedTarget
        ? matchWorkspaceDetailDocRoute(redirectedTarget)
        : null;
      if (publicDocCandidate && redirectedTarget) {
        let cancelled = false;
        const controller = new AbortController();
        const fetchService =
          defaultServerService.server.scope.get(FetchService);
        void fetchService
          .fetch(
            `/public/${encodeURIComponent(publicDocCandidate.workspaceId)}/${encodeURIComponent(publicDocCandidate.docId)}/text-meta`,
            {
              method: "HEAD",
              credentials: "omit",
              signal: controller.signal,
              timeout: 35_000,
              throwOnHttpError: false,
            },
          )
          .then((res) => {
            if (cancelled) return;
            if (res.ok || res.status === 429 || res.status === 504) {
              navigate(redirectedTarget, { replace: true });
              return;
            }
            localStorage.removeItem("last_workspace_id");
            jumpToSignIn(redirectedTarget, RouteLogic.REPLACE);
          })
          .catch(() => {
            if (cancelled || controller.signal.aborted) return;
            localStorage.removeItem("last_workspace_id");
            jumpToSignIn(redirectedTarget, RouteLogic.REPLACE);
          });
        return () => {
          cancelled = true;
          controller.abort();
        };
      }
      localStorage.removeItem("last_workspace_id");
      jumpToSignIn(redirectedTarget ?? undefined, RouteLogic.REPLACE);
      return undefined;
    }

    if (redirectedTarget) {
      navigate(redirectedTarget, { replace: true });
      return undefined;
    }

    if (searchParams.get("initCloud") === "true") {
      if (!loggedIn) {
        return undefined;
      }
      const serverId = defaultServerService.server.id;
      if (list.every((workspace) => workspace.flavour !== serverId)) {
        createCloudWorkspace();
        return undefined;
      }
      const target =
        list.find((workspace) => workspace.flavour === serverId) ?? list[0];
      openPage(target.id, defaultIndexRoute);
      return undefined;
    }

    if (list.length === 0) {
      setNavigating(false);
      return undefined;
    }

    const lastId = localStorage.getItem("last_workspace_id");
    const targetWorkspace = selectDefaultWorkspace(list, lastId);
    if (targetWorkspace) {
      openPage(targetWorkspace.id, defaultIndexRoute, RouteLogic.REPLACE);
    }
    return undefined;
  }, [
    createCloudWorkspace,
    defaultIndexRoute,
    defaultServerService,
    enableLocalWorkspace,
    jumpToSignIn,
    list,
    listIsLoading,
    location.hash,
    loggedIn,
    navigate,
    navigating,
    openPage,
    searchParams,
  ]);

  useEffect(() => {
    desktopApi?.handler.ui.pingAppLayoutReady().catch(console.error);
  }, [desktopApi]);

  useEffect(() => {
    if (listIsLoading || list.length > 0 || !enableLocalWorkspace) {
      return;
    }
    createFirstAppData(workspacesService)
      .then((created) => {
        if (!created) {
          return;
        }
        if (created.defaultPageId) {
          jumpToPage(created.meta.id, created.defaultPageId);
        } else {
          openPage(created.meta.id, "home");
        }
      })
      .catch((error) => {
        console.error("Failed to create first app data", error);
      })
      .finally(() => {
        setCreating(false);
      });
  }, [
    enableLocalWorkspace,
    jumpToPage,
    list,
    listIsLoading,
    openPage,
    workspacesService,
  ]);

  if (navigating || creating) {
    return fallback ?? <AppContainer fallback />;
  }

  return (
    children ?? (
      <Center h="100vh">
        {/* Keep the visible opener mounted while a global dialog owns focus. */}
        <WorkspaceNavigator
          open={workspaceSelectorOpen && dialogs.length === 0}
          onOpenChange={setWorkspaceSelectorOpen}
        />
      </Center>
    )
  );
}
