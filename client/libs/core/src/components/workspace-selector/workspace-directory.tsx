// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useEnableServer } from "@myoxus/core/components/hooks/myoxus/use-enable-server";
import { useSignOut } from "@myoxus/core/components/hooks/myoxus/use-sign-out";
import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { useWorkspace } from "@myoxus/core/components/hooks/use-workspace";
import { useWorkspaceInfo } from "@myoxus/core/components/hooks/use-workspace-info";
import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import {
  type AuthAccountInfo,
  AuthService,
  type Server,
  ServersService,
} from "@myoxus/core/modules/server";
import {
  canUseLocalWorkspaces,
  type WorkspaceMetadata,
  type WorkspaceProfileInfo,
  WorkspaceService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { UNTITLED_WORKSPACE_NAME } from "@myoxus/env/constant";
import { useI18n } from "@myoxus/i18n";
import {
  AccountIcon,
  ArrowDownSmallIcon,
  CloudWorkspaceIcon,
  CollaborationIcon,
  DeleteIcon,
  DoneIcon,
  InformationFillDuotoneIcon,
  LocalWorkspaceIcon,
  MoreHorizontalIcon,
  NoNetworkIcon,
  PlusIcon,
  SelfhostIcon,
  SettingsIcon,
  SignOutIcon,
  UnsyncIcon,
} from "@myoxus/icons/react";
import {
  FrameworkScope,
  LiveData,
  useLiveData,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import {
  forwardRef,
  type HTMLAttributes,
  type ReactNode,
  useCallback,
  useMemo,
} from "react";

import { useCatchEventCallback } from "../hooks/use-catch-event-hook";
import { WorkspaceAvatar } from "../workspace-avatar";

type WorkspaceStatusKey =
  "cloud" | "syncing" | "waitForUpload" | "local" | "offline" | "authRequired";

export type WorkspaceListProps = {
  items: WorkspaceMetadata[];
  onClick: (workspace: WorkspaceMetadata) => void;
  onEnableCloudClick?: (meta: WorkspaceMetadata) => void;
  onSettingClick?: (workspace: WorkspaceMetadata) => void;
};

const WORKSPACE_TYPE_BADGE_CONFIG = {
  Shared: {
    key: "com.myoxus.workspace.type.shared",
    tone: "info",
  },
  UserOwned: {
    key: "com.myoxus.workspace.type.user-owned",
    tone: "neutral",
  },
} as const;

function displayWorkspaceName(name: string | null | undefined): string {
  return name?.trim() || UNTITLED_WORKSPACE_NAME;
}

/** Server-owned workspace classification badge hidden only for Personal spaces. */
export function WorkspaceTypeBadge({
  type,
}: {
  type: "Personal" | "UserOwned" | "Shared" | undefined;
}) {
  const t = useI18n();
  if (!type || type === "Personal") return null;
  const spec = WORKSPACE_TYPE_BADGE_CONFIG[type];
  return (
    <UI.Badge
      data-myoxus-ui-role="workspace-card-type-badge"
      data-workspace-type={type}
      tone={spec.tone}
    >
      {t[spec.key]()}
    </UI.Badge>
  );
}

function StatusRow({
  kind,
  tooltip,
}: {
  kind: WorkspaceStatusKey;
  tooltip?: string;
}) {
  const t = useI18n();
  const statusMap: Record<
    WorkspaceStatusKey,
    { icon: ReactNode; text: string }
  > = {
    cloud: {
      icon: <CloudWorkspaceIcon />,
      text: t["com.myoxus.settings.workspace.state.cloud"](),
    },
    local: {
      icon: BUILD_CONFIG.isElectron ? (
        <LocalWorkspaceIcon />
      ) : (
        <InformationFillDuotoneIcon />
      ),
      text: t["com.myoxus.settings.workspace.state.local"](),
    },
    offline: {
      icon: <NoNetworkIcon />,
      text: t["com.myoxus.settings.workspace.state.offline"](),
    },
    syncing: {
      icon: <UI.Loading />,
      text: t["com.myoxus.syncing"](),
    },
    waitForUpload: {
      icon: <UnsyncIcon />,
      text: t["com.myoxus.settings.workspace.state.wait-for-upload"](),
    },
    authRequired: {
      icon: <UnsyncIcon />,
      text: t["com.myoxus.connection.status.auth-required"](),
    },
  };
  const { icon, text } = statusMap[kind];
  const node = (
    <UI.MenuInlineText
      data-myoxus-ui-role="workspace-card-status"
      prefixIcon={icon}
      tone="secondary"
    >
      {text}
    </UI.MenuInlineText>
  );
  return tooltip ? <UI.Tooltip content={tooltip}>{node}</UI.Tooltip> : node;
}

function WorkspaceSyncSummary({
  dense,
  metadata,
  profile,
}: {
  dense?: boolean;
  metadata: WorkspaceMetadata;
  profile: WorkspaceProfileInfo;
}) {
  const t = useI18n();
  const online = useSystemOnline();
  const workspace = useWorkspace(metadata);
  const localEnabled = canUseLocalWorkspaces();
  const engineReady = Boolean(
    workspace?.engine &&
    (workspace.engine.started === undefined ||
      Boolean(workspace.engine.client)),
  );
  const docState = useLiveData(
    useMemo(
      () =>
        engineReady && workspace
          ? LiveData.from(workspace.engine.doc.state$, null)
          : null,
      [engineReady, workspace],
    ),
  );
  const connectionState = useLiveData(
    useMemo(
      () =>
        engineReady && workspace?.engine.connection
          ? LiveData.from(workspace.engine.connection.state$, null)
          : null,
      [engineReady, workspace],
    ),
  );

  let statusNode: ReactNode = null;
  if (!dense) {
    if (metadata.flavour === "local") {
      statusNode = localEnabled ? <StatusRow kind="local" /> : null;
    } else if (connectionState?.phase === "auth_required") {
      statusNode = (
        <StatusRow
          kind="authRequired"
          tooltip={t["com.myoxus.connection.banner.auth-required"]()}
        />
      );
    } else if (!online || connectionState?.phase === "offline") {
      statusNode = (
        <StatusRow
          kind="offline"
          tooltip={t["com.myoxus.settings.workspace.state.offline-tooltip"]()}
        />
      );
    } else if (connectionState?.phase === "error") {
      statusNode = (
        <StatusRow
          kind="waitForUpload"
          tooltip={t["com.myoxus.connection.banner.error"]()}
        />
      );
    } else if (
      connectionState?.phase === "reconnecting" ||
      docState?.syncRetrying
    ) {
      const detail =
        docState?.syncErrorMessage ?? connectionState?.errorMessage;
      statusNode = (
        <StatusRow
          kind="waitForUpload"
          tooltip={
            detail
              ? t[
                  "com.myoxus.settings.workspace.state.reconnecting-detail-tooltip"
                ]({ message: detail })
              : t["com.myoxus.settings.workspace.state.reconnecting-tooltip"]()
          }
        />
      );
    } else if (docState && docState.syncing > 0) {
      const pct =
        docState.total > 0
          ? Math.floor(
              ((docState.total - docState.syncing) / docState.total) * 100,
            )
          : 0;
      statusNode = (
        <StatusRow
          kind="syncing"
          tooltip={
            pct > 0
              ? t[
                  "com.myoxus.settings.workspace.state.syncing-progress-tooltip"
                ]({ percent: String(pct) })
              : t["com.myoxus.settings.workspace.state.syncing-tooltip"]()
          }
        />
      );
    } else {
      statusNode = <StatusRow kind="cloud" />;
    }
  }

  return (
    <UI.SidebarIdentityText data-myoxus-ui-role="workspace-card-text">
      <UI.SidebarIdentitySummary data-myoxus-ui-role="workspace-card-title-row">
        <UI.MyoxusText
          component="span"
          data-myoxus-ui-role="workspace-card-title"
          data-testid="workspace-name"
          truncate
          typographySlot="nav"
        >
          {displayWorkspaceName(profile.name)}
        </UI.MyoxusText>
      </UI.SidebarIdentitySummary>
      {statusNode}
    </UI.SidebarIdentityText>
  );
}

/** Compact workspace switcher row for single-origin Web and native navigation lists. */
export const PureWorkspaceCard = forwardRef<
  HTMLElement,
  HTMLAttributes<HTMLElement> & {
    active?: boolean;
    avatarSize?: UI.AvatarProps["size"];
    disable?: boolean;
    workspaceMetadata: WorkspaceMetadata;
  }
>(function PureWorkspaceSwitcherRow(
  { active, avatarSize, className, disable, workspaceMetadata, ...rest },
  ref,
) {
  const info = useWorkspaceInfo(workspaceMetadata);
  const title = displayWorkspaceName(info?.name);
  const testId =
    (rest["data-testid" as keyof typeof rest] as string | undefined) ??
    "workspace-card";
  const uiRole =
    (rest["data-myoxus-ui-role" as keyof typeof rest] as string | undefined) ??
    "workspace-card";

  return (
    <UI.SidebarNavItem
      {...rest}
      ref={ref}
      actions={
        active ? (
          <DoneIcon
            aria-hidden="true"
            data-myoxus-ui-role="workspace-card-active-icon"
          />
        ) : undefined
      }
      active={active}
      className={className}
      data-myoxus-ui-role={uiRole}
      data-testid={testId}
      disabled={disable}
      leading={
        info ? (
          <WorkspaceAvatar
            colorfulFallback
            data-testid="workspace-avatar"
            meta={workspaceMetadata}
            name={title}
            size={avatarSize}
          />
        ) : (
          <UI.Skeleton height={avatarSize} width={avatarSize} />
        )
      }
      type="button"
    >
      {info ? (
        <UI.SidebarIdentityText data-myoxus-ui-role="workspace-card-text">
          <UI.SidebarIdentitySummary data-myoxus-ui-role="workspace-card-title-row">
            <UI.MyoxusText
              component="span"
              data-myoxus-ui-role="workspace-card-title"
              data-testid="workspace-name"
              truncate
              typographySlot="nav"
            >
              {title}
            </UI.MyoxusText>
          </UI.SidebarIdentitySummary>
        </UI.SidebarIdentityText>
      ) : (
        <UI.Skeleton width="100%" />
      )}
    </UI.SidebarNavItem>
  );
});

/** Workspace switcher card with localized status indicators, type badge, and gated actions. */
export const WorkspaceCard = forwardRef<
  HTMLElement,
  HTMLAttributes<HTMLElement> & {
    active?: boolean;
    avatarSize?: UI.AvatarProps["size"];
    dense?: boolean;
    disable?: boolean;
    hideCollaborationIcon?: boolean;
    infoClassName?: string;
    onClickEnableCloud?: (workspaceMetadata: WorkspaceMetadata) => void;
    onClickOpenSettings?: (workspaceMetadata: WorkspaceMetadata) => void;
    showArrowDownIcon?: boolean;
    showSyncStatus?: boolean;
    workspaceMetadata: WorkspaceMetadata;
  }
>(function WorkspaceSwitcherCard(
  {
    active,
    avatarSize,
    className,
    dense,
    disable,
    hideCollaborationIcon,
    infoClassName: _ignoredInfoClass,
    onClickEnableCloud,
    onClickOpenSettings,
    showArrowDownIcon,
    showSyncStatus,
    workspaceMetadata,
    ...rest
  },
  ref,
) {
  const t = useI18n();
  const workspacesService = useService(WorkspacesService);
  const navigate = useNavigateHelper();
  const info = useWorkspaceInfo(workspaceMetadata);
  const resolvedAvatarSize = avatarSize ?? (dense ? "xs" : "sm");
  const title = displayWorkspaceName(info?.name);
  const localEnabled = canUseLocalWorkspaces();

  const testId =
    (rest["data-testid" as keyof typeof rest] as string | undefined) ??
    "workspace-card";
  const uiRole =
    (rest["data-myoxus-ui-role" as keyof typeof rest] as string | undefined) ??
    "workspace-card";

  const onMigrate = useCatchEventCallback(
    () => onClickEnableCloud?.(workspaceMetadata),
    [onClickEnableCloud, workspaceMetadata],
  );
  const onSettings = useCatchEventCallback(
    () => onClickOpenSettings?.(workspaceMetadata),
    [onClickOpenSettings, workspaceMetadata],
  );
  const onDelete = useCatchEventCallback(async () => {
    try {
      await workspacesService.deleteWorkspace(workspaceMetadata);
      UI.notify.success({ title: t["Successfully deleted"]() });
      navigate.jumpToIndex();
    } catch {
      UI.notify.error({ title: t["com.myoxus.common.operation-failed"]() });
    }
  }, [navigate, t, workspaceMetadata, workspacesService]);

  const showDelete = Boolean(info?.isEmpty && info.isOwner);
  const showMigrate = Boolean(
    localEnabled && onClickEnableCloud && workspaceMetadata.flavour === "local",
  );
  const showSettings = Boolean(onClickOpenSettings);
  const hasInteractive = showDelete || showMigrate || showSettings;
  const hasIndicators = Boolean(
    (!hideCollaborationIcon && !info?.isOwner) || active || showArrowDownIcon,
  );

  return (
    <UI.SidebarNavItem
      {...rest}
      ref={ref}
      actions={
        hasInteractive || hasIndicators ? (
          <UI.Group gap="sm" justify="flex-end">
            {showDelete ? (
              <UI.IconButton
                data-myoxus-ui-role="button:workspace-remove"
                icon={<DeleteIcon />}
                onClick={onDelete}
                tooltip={t["com.myoxus.common.remove"]()}
                variant="danger"
              />
            ) : null}
            {showMigrate ? (
              <UI.IconButton
                data-myoxus-ui-role="button:workspace-enable-cloud"
                icon={<CloudWorkspaceIcon />}
                onClick={onMigrate}
                tooltip={t["Enable Myoxus Cloud"]()}
              />
            ) : null}
            {showSettings ? (
              <UI.IconButton
                data-myoxus-ui-role="button:workspace-settings"
                icon={<SettingsIcon />}
                onClick={onSettings}
                tooltip={t["com.myoxus.settings.workspace"]()}
              />
            ) : null}
            {!hideCollaborationIcon && !info?.isOwner ? (
              <UI.Tooltip
                content={t["com.myoxus.settings.workspace.state.joined"]()}
              >
                <CollaborationIcon aria-hidden="true" />
              </UI.Tooltip>
            ) : null}
            {active ? (
              <DoneIcon
                aria-hidden="true"
                data-myoxus-ui-role="workspace-card-active-icon"
              />
            ) : null}
            {showArrowDownIcon ? (
              <ArrowDownSmallIcon aria-hidden="true" />
            ) : null}
          </UI.Group>
        ) : undefined
      }
      actionsInteractive={hasInteractive}
      active={active}
      className={className}
      data-myoxus-ui-role={uiRole}
      data-testid={testId}
      disabled={disable}
      leading={
        info ? (
          <WorkspaceAvatar
            colorfulFallback
            data-testid="workspace-avatar"
            meta={workspaceMetadata}
            name={title}
            size={resolvedAvatarSize}
          />
        ) : (
          <UI.Skeleton height={resolvedAvatarSize} width={resolvedAvatarSize} />
        )
      }
      type="button"
    >
      {info ? (
        showSyncStatus ? (
          <WorkspaceSyncSummary
            dense={dense}
            metadata={workspaceMetadata}
            profile={info}
          />
        ) : (
          <UI.SidebarIdentityText data-myoxus-ui-role="workspace-card-text">
            <UI.SidebarIdentitySummary data-myoxus-ui-role="workspace-card-title-row">
              <UI.MyoxusText
                component="span"
                data-myoxus-ui-role="workspace-card-title"
                data-testid="workspace-name"
                truncate
                typographySlot="nav"
              >
                {title}
              </UI.MyoxusText>
              <WorkspaceTypeBadge type={info.workspaceType} />
            </UI.SidebarIdentitySummary>
          </UI.SidebarIdentityText>
        )
      ) : (
        <UI.Skeleton width="100%" />
      )}
    </UI.SidebarNavItem>
  );
});

/** Flat list rendering selectable workspace cards for one server or local section. */
export function WorkspaceList({
  items,
  onClick,
  onEnableCloudClick,
  onSettingClick,
}: WorkspaceListProps) {
  const currentId = useServiceOptional(WorkspaceService)?.workspace.id;

  return items.map((meta) => {
    const active = currentId === meta.id;
    const handleSelect = () => onClick(meta);

    return BUILD_CONFIG.isNative ? (
      <PureWorkspaceCard
        key={meta.id}
        active={active}
        data-testid="workspace-card"
        onClick={handleSelect}
        workspaceMetadata={meta}
      />
    ) : (
      <WorkspaceCard
        key={meta.id}
        active={active}
        avatarSize="xs"
        onClick={handleSelect}
        onClickEnableCloud={onEnableCloudClick}
        onClickOpenSettings={onSettingClick}
        workspaceMetadata={meta}
      />
    );
  });
}

function ServerGroupHeading(props: {
  account?: AuthAccountInfo | null;
  authStatus?: "authenticated" | "unauthenticated";
  name: string;
  onRemoveServer?: () => void;
  onSignOut?: () => void;
  serverId: string;
}) {
  const copy = useI18n();
  const isRemote = props.serverId !== "local";
  const LeadingIcon =
    props.serverId === "myoxus-cloud"
      ? CloudWorkspaceIcon
      : isRemote
        ? SelfhostIcon
        : LocalWorkspaceIcon;

  const actions = [
    ...(props.serverId !== "myoxus-cloud" && isRemote
      ? [
          {
            icon: <DeleteIcon />,
            id: "delete-server",
            label: copy["com.myoxus.server.delete"](),
            run: props.onRemoveServer,
          },
        ]
      : []),
    ...(props.authStatus === "authenticated"
      ? [
          {
            icon: <SignOutIcon />,
            id: "sign-out",
            label: copy["Sign out"](),
            run: props.onSignOut,
          },
        ]
      : []),
  ];

  const menuTrigger =
    actions.length > 0 ? (
      <UI.Menu
        items={actions.map((act) => (
          <UI.MenuItem
            key={act.id}
            onClick={act.run}
            prefixIcon={act.icon}
            type="danger"
          >
            {act.label}
          </UI.MenuItem>
        ))}
      >
        <UI.IconButton
          aria-label={copy["com.myoxus.common.more-actions"]()}
          icon={<MoreHorizontalIcon />}
        />
      </UI.Menu>
    ) : null;

  return (
    <UI.MenuDetailRow
      data-myoxus-ui-role="workspace-server-row"
      justify="start"
      right={menuTrigger}
    >
      <UI.MenuInlineText prefixIcon={<LeadingIcon />}>
        {props.name}
      </UI.MenuInlineText>
      {isRemote ? (
        <UI.MenuInlineText tone="secondary">
          {props.account?.email ?? copy["com.myoxus.auth.not-signed-in"]()}
        </UI.MenuInlineText>
      ) : null}
    </UI.MenuDetailRow>
  );
}

function RemoteAuthorityGroup(props: {
  onSelect: (meta: WorkspaceMetadata) => void;
  server: Server;
  workspaces: WorkspaceMetadata[];
}) {
  const copy = useI18n();
  const context = useService(GlobalContextService).globalContext;
  const dialogs = useService(GlobalDialogService);
  const auth = useService(AuthService);
  const servers = useService(ServersService);
  const workspacesSvc = useService(WorkspacesService);
  const nav = useNavigateHelper();
  const signOut = useSignOut();

  const heading = useLiveData(
    props.server.config$.selector((c) => c.serverName),
  );
  const account = useLiveData(auth.session.account$);
  const authState = useLiveData(auth.session.status$);
  const currentFlavour = useLiveData(context.workspaceFlavour.$);

  const deleteAuthority = useAsyncCallback(async () => {
    const replacement = workspacesSvc.list.workspaces$.value.find(
      (item) => item.flavour !== props.server.id,
    );
    await servers.removeServer(props.server.id);
    if (currentFlavour === props.server.id) {
      if (replacement) nav.openPage(replacement.id, "home");
      else nav.jumpToIndex();
    }
  }, [currentFlavour, nav, props.server.id, servers, workspacesSvc]);

  return (
    <>
      <ServerGroupHeading
        account={account}
        authStatus={authState}
        name={heading}
        onRemoveServer={deleteAuthority}
        onSignOut={signOut}
        serverId={props.server.id}
      />
      {authState === "unauthenticated" ? (
        <UI.MenuItem
          onClick={() =>
            dialogs.open("sign-in", { server: props.server.baseUrl })
          }
          prefixIcon={<AccountIcon />}
        >
          {copy["Sign in"]()}
        </UI.MenuItem>
      ) : null}
      <WorkspaceList items={props.workspaces} onClick={props.onSelect} />
    </>
  );
}

/** Grouped workspace switcher directory across primary server, gated local spaces, and extra servers. */
export function MyoxusWorkspaceList(props: {
  onClickWorkspace?: (workspaceMetadata: WorkspaceMetadata) => void;
  onEventEnd?: () => void;
  showEnableCloudButton?: boolean;
}) {
  const copy = useI18n();
  const spacesSvc = useService(WorkspacesService);
  const serversSvc = useService(ServersService);
  const dialogs = useService(GlobalDialogService);
  const migrate = useEnableServer();

  const allSpaces = useLiveData(spacesSvc.list.workspaces$);
  const allServers = useLiveData(serversSvc.servers$);
  const localWorkspacesEnabled = canUseLocalWorkspaces();

  const primary = useMemo(
    () => allServers.find((srv) => srv.id === "myoxus-cloud"),
    [allServers],
  );
  const standalones = useMemo(
    () => allServers.filter((srv) => srv.id !== "myoxus-cloud"),
    [allServers],
  );
  const remoteSpaces = useMemo(
    () => allSpaces.filter((meta) => meta.flavour !== "local"),
    [allSpaces],
  );
  const localSpaces = useMemo(
    () =>
      localWorkspacesEnabled
        ? allSpaces.filter((meta) => meta.flavour === "local")
        : [],
    [allSpaces, localWorkspacesEnabled],
  );

  const selectSpace = useCallback(
    (meta: WorkspaceMetadata) => {
      props.onClickWorkspace?.(meta);
      props.onEventEnd?.();
    },
    [props],
  );

  const migrateSpace = useCallback(
    (meta: WorkspaceMetadata) => {
      const opened = spacesSvc.open({ metadata: meta });
      migrate(opened.workspace, { onFinished: () => opened.dispose() });
    },
    [migrate, spacesSvc],
  );

  const needsDividerAfterPrimary = Boolean(
    primary &&
    ((localWorkspacesEnabled && localSpaces.length > 0) ||
      standalones.length > 0),
  );

  return (
    <>
      {primary ? (
        <FrameworkScope key={primary.id} scope={primary.scope}>
          <RemoteAuthorityGroup
            onSelect={selectSpace}
            server={primary}
            workspaces={remoteSpaces.filter((m) => m.flavour === primary.id)}
          />
        </FrameworkScope>
      ) : null}

      {needsDividerAfterPrimary ? <UI.MenuSeparator /> : null}

      {localWorkspacesEnabled ? (
        localSpaces.length > 0 ? (
          <>
            <ServerGroupHeading
              name={copy["com.myoxus.workspaceList.workspaceListType.local"]()}
              serverId="local"
            />
            <WorkspaceList
              items={localSpaces}
              onClick={selectSpace}
              onEnableCloudClick={
                props.showEnableCloudButton ? migrateSpace : undefined
              }
            />
          </>
        ) : null
      ) : null}

      {localSpaces.length > 0 && standalones.length > 0 ? (
        <UI.MenuSeparator />
      ) : null}

      {standalones.map((srv, idx) => (
        <FrameworkScope key={srv.id} scope={srv.scope}>
          <RemoteAuthorityGroup
            onSelect={selectSpace}
            server={srv}
            workspaces={remoteSpaces.filter((m) => m.flavour === srv.id)}
          />
          {idx < standalones.length - 1 ? <UI.MenuSeparator /> : null}
        </FrameworkScope>
      ))}

      {BUILD_CONFIG.isNative ? (
        <>
          <UI.MenuSeparator />
          <UI.MenuItem
            block
            data-testid="new-server"
            onClick={() => {
              dialogs.open("sign-in", { step: "addStandalone" });
              props.onEventEnd?.();
            }}
            prefixIcon={<PlusIcon />}
          >
            {copy["com.myoxus.workspaceList.addServer"]()}
          </UI.MenuItem>
        </>
      ) : null}
      <UI.MenuSeparator />
    </>
  );
}
