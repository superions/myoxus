// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useEnableServer } from "@myoxus/core/components/hooks/myoxus/use-enable-server";
import { ShareInfoService } from "@myoxus/core/modules/share-doc";
import {
  canUseLocalWorkspaces,
  type Workspace,
  type WorkspaceMetadata,
} from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { CloudWorkspaceIcon, LockIcon, PublishIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import track from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import {
  forwardRef,
  type ReactNode,
  Suspense,
  useCallback,
  useEffect,
  useState,
} from "react";
import { ErrorBoundary } from "react-error-boundary";

import { AccessAndInviteTab, PrivateLinkCopyFooter } from "./access-and-invite";
import { ShareExportTab } from "./public-and-export";

export interface ShareMenuProps {
  workspaceMetadata: WorkspaceMetadata;
  currentPage: Store;
  onEnableServer: () => void;
  disabled?: boolean;
  disabledReason?: string;
  onOpenShareModal?: (open: boolean) => void;
  children?: ReactNode;
}

export interface SharePageModalProps {
  workspace: Workspace;
  page: Store;
  onEnableServer?: () => void;
}

type ShareSectionKey = "share" | "export";

function LocalWorkspaceShareNotice({
  currentPage,
  onEnableServer,
  workspaceMetadata,
}: ShareMenuProps) {
  const copy = useI18n();
  const supportsLocalSpaces = canUseLocalWorkspaces();

  return (
    <UI.Stack data-myoxus-ui-role="share-menu-page" gap="md">
      {supportsLocalSpaces ? (
        <UI.SurfaceListItem
          appearance="card"
          data-myoxus-ui-role="share-menu-local-cloud-panel"
          density="card"
          layout="column"
        >
          <UI.Group align="flex-start" gap="sm" wrap="nowrap">
            <UI.SurfaceListItemIcon>
              <CloudWorkspaceIcon />
            </UI.SurfaceListItemIcon>
            <UI.SurfaceListItemMain grow>
              <UI.SurfaceListText kind="card-title">
                {copy["com.myoxus.share-menu.EnableCloudDescription"]()}
              </UI.SurfaceListText>
              <UI.SurfaceListText kind="description">
                {copy["com.myoxus.share-menu.ShareViaExportDescription"]()}
              </UI.SurfaceListText>
            </UI.SurfaceListItemMain>
          </UI.Group>
          <UI.Button
            data-testid="share-menu-enable-myoxus-cloud-button"
            onClick={onEnableServer}
            variant="primary"
          >
            {copy["Enable Myoxus Cloud"]()}
          </UI.Button>
        </UI.SurfaceListItem>
      ) : (
        <UI.MyoxusText tone="secondary" typographySlot="body-small">
          {copy["com.myoxus.share-menu.ShareViaExportDescription"]()}
        </UI.MyoxusText>
      )}
      <UI.Divider />
      <PrivateLinkCopyFooter
        docId={currentPage.id}
        workspaceId={workspaceMetadata.id}
      />
    </UI.Stack>
  );
}

function CloudAccessErrorBoundary(props: ShareMenuProps) {
  const copy = useI18n();
  const shareInfo = useService(ShareInfoService).shareInfo;

  return (
    <ErrorBoundary
      fallbackRender={({ resetErrorBoundary }) => (
        <UI.Alert
          color="myoxusError"
          title={copy["com.myoxus.common.operation-failed"]()}
        >
          <UI.Button
            onClick={() => {
              shareInfo.revalidate();
              resetErrorBoundary();
            }}
            variant="secondary"
          >
            {copy["Retry"]()}
          </UI.Button>
        </UI.Alert>
      )}
    >
      <Suspense
        fallback={
          <UI.Stack gap="sm">
            <UI.Skeleton height="2.25rem" />
            <UI.Skeleton height="4rem" />
          </UI.Stack>
        }
      >
        <AccessAndInviteTab
          currentPage={props.currentPage}
          workspaceMetadata={props.workspaceMetadata}
        />
      </Suspense>
    </ErrorBoundary>
  );
}

const ShareStatusTriggerButton = forwardRef<
  HTMLButtonElement,
  {
    disabled?: boolean;
    disabledReason?: string;
    isLocalSpace: boolean;
    onClick?: () => void;
  }
>(function ShareStatusTriggerButton(
  { disabled, disabledReason, isLocalSpace, onClick, ...rest },
  ref,
) {
  const copy = useI18n();
  const shareInfoService = useService(ShareInfoService);
  const shared = Boolean(useLiveData(shareInfoService.shareInfo.isShared$));

  useEffect(() => {
    if (disabled || isLocalSpace) return;
    shareInfoService.shareInfo.revalidate();
  }, [disabled, isLocalSpace, shareInfoService]);

  const isPublic = !isLocalSpace && shared;
  const tooltip =
    disabled && disabledReason
      ? disabledReason
      : isPublic
        ? copy["com.myoxus.share-menu.option.link.readonly.description"]()
        : copy["com.myoxus.share-menu.option.link.no-access.description"]();

  return (
    <UI.Tooltip content={tooltip}>
      <UI.Button
        {...rest}
        ref={ref}
        data-myoxus-ui-role="share-menu-trigger-button"
        data-testid={
          isLocalSpace ? "local-share-menu-button" : "cloud-share-menu-button"
        }
        disabled={disabled}
        onClick={onClick}
        prefix={isPublic ? <PublishIcon /> : <LockIcon />}
        variant="primary"
      >
        {copy["com.myoxus.share-menu.shareButton"]()}
      </UI.Button>
    </UI.Tooltip>
  );
});

/** Calm two-tab share panel: Tab 1 owns collaborator + public sharing, Tab 2 owns export & print. */
export function ShareMenuContent(props: ShareMenuProps) {
  const copy = useI18n();
  const [section, setSection] = useState<ShareSectionKey>("share");
  const cloudBacked = props.workspaceMetadata.flavour !== "local";
  const showExportTab = !BUILD_CONFIG.isMobileEdition;

  const shareBody = cloudBacked ? (
    <CloudAccessErrorBoundary {...props} />
  ) : (
    <LocalWorkspaceShareNotice {...props} />
  );

  if (!showExportTab) {
    return (
      <UI.Stack data-myoxus-ui-role="share-menu" gap="md">
        {shareBody}
      </UI.Stack>
    );
  }

  return (
    <UI.Stack data-myoxus-ui-role="share-menu" gap="md">
      <UI.Tabs
        layout="embedded"
        onValueChange={(candidate) => {
          if (candidate === "share" || candidate === "export") {
            setSection(candidate);
          }
        }}
        value={section}
        variant="default"
      >
        <UI.TabsList>
          <UI.TabsTrigger grow value="share">
            {copy["com.myoxus.share-menu.shareButton"]()}
          </UI.TabsTrigger>
          <UI.TabsTrigger grow value="export">
            {copy["Export"]()}
          </UI.TabsTrigger>
        </UI.TabsList>

        <UI.TabsContent flush layout="stack" value="share">
          {shareBody}
        </UI.TabsContent>

        <UI.TabsContent flush layout="stack" value="export">
          <ShareExportTab />
        </UI.TabsContent>
      </UI.Tabs>
    </UI.Stack>
  );
}

/** Popover trigger wrapper retained for menu-based callers. */
export function ShareMenu(props: ShareMenuProps) {
  const isLocalSpace = props.workspaceMetadata.flavour === "local";
  if (isLocalSpace && !canUseLocalWorkspaces()) {
    return null;
  }

  const trigger = props.children ?? (
    <ShareStatusTriggerButton
      disabled={props.disabled}
      disabledReason={props.disabledReason}
      isLocalSpace={isLocalSpace}
    />
  );

  if (props.disabled) {
    return trigger;
  }

  return (
    <UI.Menu
      contentOptions={{
        align: "end",
        "data-testid": isLocalSpace ? "local-share-menu" : "cloud-share-menu",
        panelPadding: "comfortable",
        panelWidth: "large",
      }}
      items={<ShareMenuContent {...props} />}
      rootOptions={{
        modal: false,
        onOpenChange: (open) => {
          if (open) {
            track.$.sharePanel.$.open();
          }
          props.onOpenShareModal?.(open);
        },
      }}
    >
      {trigger}
    </UI.Menu>
  );
}

/** Standalone modal trigger button for document sharing. */
export function SharePageButton({
  onEnableServer,
  page,
  workspace,
}: SharePageModalProps) {
  const copy = useI18n();
  const migrateWorkspaceToServer = useEnableServer();
  const [dialogVisible, setDialogVisible] = useState(false);
  const isLocalSpace = workspace.meta.flavour === "local";

  const triggerServerMigration = useCallback(() => {
    setDialogVisible(false);
    if (onEnableServer) {
      onEnableServer();
      return;
    }
    migrateWorkspaceToServer(workspace, { openPageId: page.id });
  }, [migrateWorkspaceToServer, onEnableServer, page.id, workspace]);

  const handleOpenChange = useCallback((open: boolean) => {
    if (open) {
      track.$.sharePanel.$.open();
    }
    setDialogVisible(open);
  }, []);

  if (isLocalSpace && !canUseLocalWorkspaces()) {
    return null;
  }

  return (
    <>
      <ShareStatusTriggerButton
        isLocalSpace={isLocalSpace}
        onClick={() => handleOpenChange(true)}
      />
      <UI.Modal
        contentOptions={{ "data-testid": "document-share-dialog" }}
        onOpenChange={handleOpenChange}
        open={dialogVisible}
        title={copy["com.myoxus.share-menu.shareButton"]()}
        width="lg"
      >
        <ShareMenuContent
          currentPage={page}
          onEnableServer={triggerServerMigration}
          workspaceMetadata={workspace.meta}
        />
      </UI.Modal>
    </>
  );
}
