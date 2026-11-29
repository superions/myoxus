// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { ShareInfoService } from "@myoxus/core/modules/share-doc";
import {
  canUseLocalWorkspaces,
  type Workspace,
  type WorkspaceMetadata,
} from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { CloudWorkspaceIcon, ShareIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import { Suspense, useCallback, useState } from "react";
import { ErrorBoundary } from "react-error-boundary";

import { AccessAndInviteTab, PrivateLinkCopyFooter } from "./access-and-invite";
import { PublicAndExportTab } from "./public-and-export";

export interface ShareMenuProps {
  workspaceMetadata: WorkspaceMetadata;
  currentPage: Store;
  onEnableServer: () => void;
}

export interface SharePageModalProps {
  workspace: Workspace;
  page: Store;
  onEnableServer?: () => void;
}

type ShareSectionKey = "access" | "public";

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
            <UI.Skeleton height={36} />
            <UI.Skeleton height={64} />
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

/** Calm two-tab share panel separating collaborator access from public sharing and export. */
export function ShareMenuContent(props: ShareMenuProps) {
  const copy = useI18n();
  const [section, setSection] = useState<ShareSectionKey>("access");
  const cloudBacked = props.workspaceMetadata.flavour !== "local";

  return (
    <UI.Stack data-myoxus-ui-role="share-menu" gap="md">
      <UI.Tabs
        layout="embedded"
        onValueChange={(candidate) => {
          if (candidate === "access" || candidate === "public") {
            setSection(candidate);
          }
        }}
        value={section}
      >
        <UI.TabsList variant="panel">
          <UI.TabsTrigger grow value="access" variant="panel">
            {copy["com.myoxus.share-menu.shareButton"]()}
          </UI.TabsTrigger>
          <UI.TabsTrigger grow value="public" variant="panel">
            {copy["Export"]()}
          </UI.TabsTrigger>
        </UI.TabsList>

        <UI.TabsContent flush layout="stack" value="access">
          {cloudBacked ? (
            <CloudAccessErrorBoundary {...props} />
          ) : (
            <LocalWorkspaceShareNotice {...props} />
          )}
        </UI.TabsContent>

        <UI.TabsContent flush layout="stack" value="public">
          <PublicAndExportTab
            currentPage={props.currentPage}
            isCloudWorkspace={cloudBacked}
          />
        </UI.TabsContent>
      </UI.Tabs>
    </UI.Stack>
  );
}

/** Popover trigger wrapper retained for menu-based callers. */
export function ShareMenu(props: ShareMenuProps) {
  const copy = useI18n();
  const isLocalSpace = props.workspaceMetadata.flavour === "local";
  if (isLocalSpace && !canUseLocalWorkspaces()) {
    return null;
  }

  return (
    <UI.Menu
      contentOptions={{
        "data-testid": isLocalSpace ? "local-share-menu" : "cloud-share-menu",
      }}
      items={<ShareMenuContent {...props} />}
    >
      <UI.Button
        data-testid={
          isLocalSpace ? "local-share-menu-button" : "cloud-share-menu-button"
        }
        prefix={<ShareIcon />}
        variant="plain"
      >
        {copy["com.myoxus.share-menu.shareButton"]()}
      </UI.Button>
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
  const [dialogVisible, setDialogVisible] = useState(false);
  const triggerServerMigration = useCallback(() => {
    setDialogVisible(false);
    onEnableServer?.();
  }, [onEnableServer]);

  if (workspace.meta.flavour === "local" && !canUseLocalWorkspaces()) {
    return null;
  }

  return (
    <>
      <UI.Button
        data-testid="cloud-share-menu-button"
        onClick={() => setDialogVisible(true)}
        prefix={<ShareIcon />}
        variant="plain"
      >
        {copy["com.myoxus.share-menu.shareButton"]()}
      </UI.Button>
      <UI.Modal
        contentOptions={{ "data-testid": "document-share-dialog" }}
        onOpenChange={setDialogVisible}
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
