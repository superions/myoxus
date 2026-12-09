import { MyoxusErrorBoundary } from "@myoxus/core/components/myoxus/myoxus-error-boundary";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftSmallIcon,
  ArrowRightSmallIcon,
  CloseIcon,
  InformationPanelIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Box,
  HeaderActionGroup,
  IconButton,
  WorkbenchContextPanelToggleButton,
  WorkbenchRouteEdgeActionSlot,
  WorkbenchRouteFooter,
  WorkbenchRouteHeader,
  WorkbenchRouteHeaderSlot,
  WorkbenchRouteRoot,
  WorkbenchRouteSurface,
} from "@myoxus/ui-facade";
import { Suspense, useCallback, useEffect, useRef, useState } from "react";
import { Outlet } from "react-router";

import { AppSidebarService } from "../../app-sidebar";
import { AppSidebarToggle } from "../../app-sidebar/views";
import { ViewService } from "../services/view";
import { WorkbenchService } from "../services/workbench";
import { WorkbenchContextPanel } from "./context-panel/workbench-context-panel";
import { useIsActiveView } from "./use-is-active-view";
import { useViewPosition } from "./use-view-position";
import {
  useHasViewFooter,
  ViewBodyTarget,
  ViewFooterTarget,
  ViewHeaderTarget,
} from "./view-islands";
import { WorkbenchSurfaceScrollProvider } from "./workbench-surface-scroll";

export interface Props {
  route: {
    Component: React.ComponentType;
  };
}

const ToggleButton = ({
  buttonRef,
  onToggle,
  open,
}: {
  buttonRef: React.RefObject<HTMLButtonElement | null>;
  onToggle?: () => void;
  open: boolean;
}) => {
  const t = useI18n();
  return (
    <WorkbenchContextPanelToggleButton
      ref={buttonRef}
      onClick={onToggle}
      aria-expanded={open}
      aria-label={t["com.myoxus.keyboardShortcuts.expandOrCollapseSidebar"]()}
      data-testid="context-panel-toggle"
      variant={open ? "secondary" : "plain"}
    >
      <InformationPanelIcon />
    </WorkbenchContextPanelToggleButton>
  );
};

const PaneHistoryButtons = () => {
  const t = useI18n();
  const view = useService(ViewService).view;
  const [navState, setNavState] = useState(() => ({
    backable: view.history.index > 0 && view.history.entries.length > 1,
    forwardable: view.history.index < view.history.entries.length - 1,
  }));

  useEffect(() => {
    const sync = () => {
      setNavState({
        backable: view.history.index > 0 && view.history.entries.length > 1,
        forwardable: view.history.index < view.history.entries.length - 1,
      });
    };
    sync();
    return view.history.listen(sync);
  }, [view]);

  return (
    <HeaderActionGroup data-myoxus-ui-role="web-pane-navigation-actions">
      <IconButton
        size="sm"
        aria-label={t["Go Back"]()}
        tooltip={t["Go Back"]()}
        tooltipShortcut={["$mod", "["]}
        data-testid="workbench-pane-back"
        disabled={!navState.backable}
        onClick={() => view.history.back()}
      >
        <ArrowLeftSmallIcon />
      </IconButton>
      <IconButton
        size="sm"
        aria-label={t["Go Forward"]()}
        tooltip={t["Go Forward"]()}
        tooltipShortcut={["$mod", "]"]}
        data-testid="workbench-pane-forward"
        disabled={!navState.forwardable}
        onClick={() => view.history.forward()}
      >
        <ArrowRightSmallIcon />
      </IconButton>
    </HeaderActionGroup>
  );
};

export const RouteContainer = () => {
  const viewPosition = useViewPosition();
  const isActiveView = useIsActiveView();
  const appSidebarService = useService(AppSidebarService).sidebar;
  const leftSidebarOpen = useLiveData(appSidebarService.open$);
  const workbench = useService(WorkbenchService).workbench;
  const views = useLiveData(workbench.views$);
  const view = useService(ViewService).view;
  const contextSurfaces = useLiveData(view.contextSurfaces$);
  const toolLayout = useLiveData(view.toolLayout$);
  const contextPanelOpen = useLiveData(workbench.contextPanelOpen$);
  const viewportBounded = useLiveData(view.bodyViewportBounded$);
  const contextPanelToggleRef = useRef<HTMLButtonElement | null>(null);
  const surfaceScrollViewportRef = useRef<HTMLDivElement | null>(null);
  const handleToggleContextPanel = useCallback(() => {
    workbench.toggleContextPanel();
  }, [workbench]);
  const handleClosePane = useCallback(() => {
    workbench.close(view);
  }, [view, workbench]);

  const showSwitch = !BUILD_CONFIG.isElectron && viewPosition.isFirst;
  const showWebPaneHistory = !BUILD_CONFIG.isElectron;
  const showPaneClose = views.length > 1;
  const t = useI18n();

  const contextAvailable =
    isActiveView &&
    contextSurfaces.some((surface) =>
      toolLayout.visibleToolIds.includes(surface.id),
    );
  const contextVisible = contextAvailable && Boolean(contextPanelOpen);
  const hasFooter = useHasViewFooter(view.id);

  return (
    <WorkbenchSurfaceScrollProvider viewportRef={surfaceScrollViewportRef}>
      <WorkbenchRouteRoot data-workbench-view-id={view.id}>
        <WorkbenchRouteHeader
          showSwitch={showSwitch && !leftSidebarOpen}
          splitView={showPaneClose}
          data-testid="workbench-view-header"
        >
          {(showSwitch && !leftSidebarOpen) || showWebPaneHistory ? (
            <WorkbenchRouteEdgeActionSlot>
              {showSwitch && !leftSidebarOpen ? <AppSidebarToggle /> : null}
              {showWebPaneHistory ? <PaneHistoryButtons /> : null}
            </WorkbenchRouteEdgeActionSlot>
          ) : null}
          <WorkbenchRouteHeaderSlot>
            <Box
              component={ViewHeaderTarget}
              viewId={view.id}
              data-myoxus-ui-role="workbench-view-header-target"
              display="flex"
              flex="1 1 auto"
              miw={0}
              w="100%"
            />
          </WorkbenchRouteHeaderSlot>
          {showPaneClose ||
          (!BUILD_CONFIG.isElectron &&
            isActiveView &&
            contextSurfaces.length > 0) ? (
            <WorkbenchRouteEdgeActionSlot>
              {showPaneClose ? (
                <IconButton
                  size="sm"
                  aria-label={t["com.myoxus.workbench.split-view-menu.close"]()}
                  tooltip={t["com.myoxus.workbench.split-view-menu.close"]()}
                  data-testid="workbench-pane-close"
                  onClick={handleClosePane}
                >
                  <CloseIcon />
                </IconButton>
              ) : null}
              {!BUILD_CONFIG.isElectron &&
              isActiveView &&
              contextSurfaces.length > 0 ? (
                <ToggleButton
                  buttonRef={contextPanelToggleRef}
                  open={Boolean(contextPanelOpen)}
                  onToggle={handleToggleContextPanel}
                />
              ) : null}
            </WorkbenchRouteEdgeActionSlot>
          ) : null}
        </WorkbenchRouteHeader>

        <MyoxusErrorBoundary>
          <Suspense>
            <Outlet />
          </Suspense>
        </MyoxusErrorBoundary>
        <WorkbenchRouteSurface
          viewportBounded={viewportBounded}
          context={
            contextAvailable ? (
              <WorkbenchContextPanel returnFocusRef={contextPanelToggleRef} />
            ) : null
          }
          contextVisible={contextVisible}
          ref={surfaceScrollViewportRef}
        >
          <Box
            component={ViewBodyTarget}
            viewId={view.id}
            data-myoxus-ui-role="workbench-view-body-target"
            display="flex"
            flex="1 1 auto"
            mih={0}
            miw={0}
            w="100%"
          />
        </WorkbenchRouteSurface>
        {hasFooter ? (
          <WorkbenchRouteFooter
            splitView={showPaneClose}
            data-testid="workbench-view-footer"
          >
            <Box
              component={ViewFooterTarget}
              viewId={view.id}
              data-myoxus-ui-role="workbench-view-footer-target"
              display="flex"
              flex="1 1 auto"
              miw={0}
              w="100%"
            />
          </WorkbenchRouteFooter>
        ) : null}
      </WorkbenchRouteRoot>
    </WorkbenchSurfaceScrollProvider>
  );
};
