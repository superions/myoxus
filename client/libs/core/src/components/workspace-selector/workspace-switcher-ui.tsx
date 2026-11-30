// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { AuthService, DefaultServerService } from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import {
  canUseLocalWorkspaces,
  type WorkspaceMetadata,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { ServerFeature } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { ImportIcon, PlusIcon } from "@myoxus/icons/react";
import {
  useLiveData,
  useService,
  useServiceOptional,
  useServices,
} from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  type ReactNode,
  type RefObject,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

import { MyoxusWorkspaceList, WorkspaceCard } from "./workspace-directory";

export type CreatedWorkspaceOutcome = {
  defaultDocId?: string;
  metadata: WorkspaceMetadata;
};

export type UserWithWorkspaceListProps = {
  onClickWorkspace?: (workspace: WorkspaceMetadata) => void;
  onCreatedWorkspace?: (payload: CreatedWorkspaceOutcome) => void;
  onEventEnd?: () => void;
  returnFocusRef?: RefObject<HTMLElement | null>;
  showEnableCloudButton?: boolean;
};

export type WorkspaceSelectorProps = {
  className?: string;
  dense?: boolean;
  disable?: boolean;
  menuContentOptions?: UI.MenuProps["contentOptions"];
  onCreatedWorkspace?: (payload: CreatedWorkspaceOutcome) => void;
  onOpenChange?: (open: boolean) => void;
  onSelectWorkspace?: (workspaceMetadata: WorkspaceMetadata) => void;
  open?: boolean;
  showArrowDownIcon?: boolean;
  showEnableCloudButton?: boolean;
  showSyncStatus?: boolean;
  workspaceMetadata?: WorkspaceMetadata;
};

function withViewTransition(callback: () => void) {
  const start = document.startViewTransition?.bind(document);
  if (!start) {
    callback();
    return;
  }
  start(() => {
    callback();
    return new Promise<void>((done) => {
      window.setTimeout(done, 150);
    });
  });
}

/** Block-level menu item helper for workspace switcher footer actions. */
export function WorkspaceMenuAction(props: {
  children: ReactNode;
  icon: ReactNode;
  onClick?: () => void;
  testId?: string;
}) {
  return (
    <UI.MenuItem
      block
      data-testid={props.testId}
      onClick={props.onClick}
      prefixIcon={props.icon}
    >
      {props.children}
    </UI.MenuItem>
  );
}

/** Import and create-workspace footer actions for the workspace switcher menu. */
export function AddWorkspace(props: {
  onAddWorkspace?: () => void;
  onNewWorkspace?: () => void;
}) {
  const copy = useI18n();
  const serverCfg = useLiveData(
    useService(DefaultServerService).server.config$,
  );
  const supportsLocal =
    canUseLocalWorkspaces() &&
    (BUILD_CONFIG.isNative ||
      serverCfg.features.includes(ServerFeature.LocalWorkspace));

  const footerItems = [
    {
      action: props.onAddWorkspace,
      icon: <ImportIcon />,
      id: "import",
      label: copy["com.myoxus.cmdk.import-workspace"](),
      testId: "add-workspace",
    },
    {
      action: props.onNewWorkspace,
      icon: <PlusIcon />,
      id: "create",
      label: supportsLocal
        ? copy["com.myoxus.workspaceList.addWorkspace.create"]()
        : copy["com.myoxus.workspaceList.addWorkspace.create-cloud"](),
      testId: "new-workspace",
    },
  ];

  return (
    <>
      {footerItems.map((entry) => (
        <WorkspaceMenuAction
          key={entry.id}
          icon={entry.icon}
          onClick={entry.action}
          testId={entry.testId}
        >
          {entry.label}
        </WorkspaceMenuAction>
      ))}
    </>
  );
}

/** Native-only menu action adding an additional standalone Myoxus server authority. */
export function AddServer(props: { onEventEnd?: () => void }) {
  const copy = useI18n();
  const dialogs = useService(GlobalDialogService);

  if (!BUILD_CONFIG.isNative) {
    return null;
  }

  return (
    <>
      <UI.MenuSeparator />
      <WorkspaceMenuAction
        icon={<PlusIcon />}
        onClick={() => {
          dialogs.open("sign-in", { step: "addStandalone" });
          props.onEventEnd?.();
        }}
        testId="new-server"
      >
        {copy["com.myoxus.workspaceList.addServer"]()}
      </WorkspaceMenuAction>
    </>
  );
}

/** Sign-in promo item surfaced inside unauthenticated workspace menus. */
export function SignInItem() {
  const copy = useI18n();
  const dialogs = useService(GlobalDialogService);

  return (
    <UI.MenuItem
      block
      data-testid="cloud-signin-button"
      onClick={() => {
        track.$.navigationPanel.workspaceList.requestSignIn();
        dialogs.open("sign-in", {});
      }}
      prefixIcon={
        <UI.BrandAssetImage alt="Myoxus Product Mark" slot="productMark" />
      }
    >
      <UI.SidebarIdentityText data-myoxus-ui-role="workspace-sign-in-text">
        <UI.MyoxusText component="span" truncate typographySlot="nav">
          {copy["com.myoxus.workspace.cloud.auth"]()}
        </UI.MyoxusText>
        <UI.MyoxusText
          component="span"
          tone="secondary"
          truncate
          typographySlot="body-small"
        >
          {copy["com.myoxus.workspace.cloud.description"]()}
        </UI.MyoxusText>
      </UI.SidebarIdentityText>
    </UI.MenuItem>
  );
}

/** Scrollable workspace picker menu panel combining remote/local spaces with create/import footer. */
export function UserWithWorkspaceList(props: UserWithWorkspaceListProps) {
  const dialogs = useService(GlobalDialogService);
  const defaultServer = useService(DefaultServerService).server;
  const session = useLiveData(useService(AuthService).session.session$);
  const authenticated = session.status === "authenticated";

  const { onCreatedWorkspace, onEventEnd, returnFocusRef } = props;

  const triggerCreate = useCallback(() => {
    const localAllowed =
      canUseLocalWorkspaces() &&
      (BUILD_CONFIG.isNative ||
        defaultServer.config$.value.features.includes(
          ServerFeature.LocalWorkspace,
        ));

    if (!authenticated && !localAllowed) {
      dialogs.open("sign-in", {});
      return;
    }

    track.$.navigationPanel.workspaceList.createWorkspace();
    dialogs.open("create-workspace", { returnFocusRef }, (created) => {
      if (created) onCreatedWorkspace?.(created);
    });
    onEventEnd?.();
  }, [
    authenticated,
    defaultServer,
    dialogs,
    onCreatedWorkspace,
    onEventEnd,
    returnFocusRef,
  ]);

  const triggerImport = useCallback(() => {
    track.$.navigationPanel.workspaceList.createWorkspace({
      control: "import",
    });
    dialogs.open("import-workspace", undefined, (imported) => {
      if (imported) onCreatedWorkspace?.({ metadata: imported.workspace });
    });
    onEventEnd?.();
  }, [dialogs, onCreatedWorkspace, onEventEnd]);

  return (
    <UI.MenuPanel
      data-myoxus-ui-role="workspace-menu-panel"
      panelWidth="comfortable"
    >
      <UI.MenuScrollableSection
        data-myoxus-ui-role="workspace-menu-scroll"
        maxHeight="default"
      >
        <MyoxusWorkspaceList
          onClickWorkspace={props.onClickWorkspace}
          onEventEnd={props.onEventEnd}
          showEnableCloudButton={props.showEnableCloudButton}
        />
      </UI.MenuScrollableSection>
      <UI.MenuSection data-myoxus-ui-role="workspace-menu-footer">
        <AddWorkspace
          onAddWorkspace={triggerImport}
          onNewWorkspace={triggerCreate}
        />
      </UI.MenuSection>
    </UI.MenuPanel>
  );
}

/** Controlled or uncontrolled workspace switcher dropdown anchored to a WorkspaceCard trigger. */
export function WorkspaceSelector(props: WorkspaceSelectorProps) {
  const copy = useI18n();
  const { globalContextService, workspacesService } = useServices({
    GlobalContextService,
    WorkspacesService,
  });
  const anchorRef = useRef<HTMLElement | null>(null);
  const [localOpen, setLocalOpen] = useState(false);

  const expanded = props.open ?? localOpen;
  const setExpanded = useCallback(
    (next: boolean) => {
      if (props.onOpenChange) props.onOpenChange(next);
      else setLocalOpen(next);
    },
    [props],
  );

  const openPanel = useCallback(() => {
    track.$.navigationPanel.workspaceList.open();
    setExpanded(true);
  }, [setExpanded]);

  const closePanel = useCallback(() => setExpanded(false), [setExpanded]);

  const activeId = useLiveData(
    globalContextService.globalContext.workspaceId.$,
  );
  const activeMeta = useLiveData(
    activeId ? workspacesService.list.workspace$(activeId) : null,
  );
  const targetMeta = props.workspaceMetadata ?? activeMeta;

  useEffect(() => {
    if (expanded) workspacesService.list.revalidate();
  }, [expanded, workspacesService]);

  const cardAttrs = {
    className: props.className,
    "data-myoxus-ui-role": "workspace-card",
    "data-testid": "current-workspace-card",
    dense: props.dense,
    disable: props.disable,
    hideCollaborationIcon: true,
    onClick: openPanel,
    showArrowDownIcon: props.showArrowDownIcon,
    showSyncStatus: props.showSyncStatus,
    workspaceMetadata: targetMeta,
  };

  const triggerNode = targetMeta ? (
    <WorkspaceCard
      ref={anchorRef}
      {...cardAttrs}
      workspaceMetadata={targetMeta}
    />
  ) : (
    <UI.SidebarNavItem ref={anchorRef} onClick={openPanel}>
      {copy["com.myoxus.rootAppSidebar.workspaces"]()}
    </UI.SidebarNavItem>
  );

  return (
    <UI.Menu
      contentOptions={{
        onEscapeKeyDown: closePanel,
        onInteractOutside: closePanel,
        panelWidth: "comfortable",
        ...props.menuContentOptions,
      }}
      items={
        <UserWithWorkspaceList
          onClickWorkspace={props.onSelectWorkspace}
          onCreatedWorkspace={props.onCreatedWorkspace}
          onEventEnd={closePanel}
          returnFocusRef={anchorRef}
          showEnableCloudButton={props.showEnableCloudButton}
        />
      }
      rootOptions={{ onOpenChange: setExpanded, open: expanded }}
    >
      {triggerNode}
    </UI.Menu>
  );
}

/** Navigation-wired WorkspaceSelector that transitions routes on selection or creation. */
export function WorkspaceNavigator(props: WorkspaceSelectorProps) {
  const { jumpToPage } = useNavigateHelper();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;

  const handleSelect = useCallback(
    (meta: WorkspaceMetadata) => {
      props.onSelectWorkspace?.(meta);
      withViewTransition(() => {
        if (workbench) {
          for (const view of workbench.views$.value) {
            if (view !== workbench.activeView$.value) workbench.close(view);
          }
        }
        jumpToPage(meta.id, "home");
      });
    },
    [jumpToPage, props, workbench],
  );

  const handleCreated = useCallback(
    (payload: CreatedWorkspaceOutcome) => {
      props.onCreatedWorkspace?.(payload);
      withViewTransition(() => {
        jumpToPage(payload.metadata.id, payload.defaultDocId ?? "home");
      });
    },
    [jumpToPage, props],
  );

  return (
    <WorkspaceSelector
      {...props}
      onCreatedWorkspace={handleCreated}
      onSelectWorkspace={handleSelect}
    />
  );
}
