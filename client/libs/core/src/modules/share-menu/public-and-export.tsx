// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { useExportPage } from "@myoxus/core/components/hooks/myoxus/use-export-page";
import {
  ExportMenuItems,
  PrintMenuItems,
} from "@myoxus/core/components/page-list/export-menu";
import { EditorService } from "@myoxus/core/modules/editor";
import { MermaidDiagramsService } from "@myoxus/core/modules/mermaid-diagrams";
import {
  ServerService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { useShareInfo } from "@myoxus/core/modules/share-doc";
import { WorkspaceShareSettingService } from "@myoxus/core/modules/share-setting";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { PublicDocMode } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { CheckIcon, CopyIcon, GlobeIcon, LockIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import track from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import { useEffect } from "react";

import {
  canonicalPublicDocUrl,
  PublicControlMenuItems,
} from "./view/share-menu/general-access/public-control-menu-items";

type ShareCopy = ReturnType<typeof useI18n>;

function resolvePublicationBoundaryReason(
  copy: ShareCopy,
  {
    enableSharing,
    publicDeliveryEnabled,
    workspacePublic,
  }: {
    publicDeliveryEnabled: boolean | null;
    enableSharing: boolean | null;
    workspacePublic: boolean | null;
  },
): string {
  // Keep exact 4-branch precedence matching PublicControlMenuItems (c4fc9602b).
  if (!publicDeliveryEnabled) {
    return copy["com.myoxus.public-sharing.server-disabled"]();
  }
  if (enableSharing === false) {
    return copy["com.myoxus.public-sharing.workspace-sharing-disabled"]();
  }
  if (workspacePublic === false) {
    return copy["com.myoxus.public-sharing.workspace-private"]();
  }
  return copy["com.myoxus.public-sharing.workspace-state-unavailable"]();
}

/**
 * General-access public link row embedded inside Tab 1 ("Share").
 * Uses c4fc9602b status semantics (private vs. public active vs. publication suspended)
 * and fails closed when the caller lacks Doc_Publish.
 */
export function PublicLinkAccessSection({
  allowEdgeless = true,
  currentPage,
  docId,
}: {
  allowEdgeless?: boolean;
  currentPage?: Store;
  docId?: string;
}) {
  const copy = useI18n();
  const targetDocId = docId ?? currentPage?.id ?? "";
  const serverBaseUrl = useService(ServerService).server.baseUrl;
  const shareInfo = useShareInfo(targetDocId);
  const activeWorkspaceId = useService(WorkspaceService).workspace.id;
  const publicationPreview = useService(
    WorkspaceShareSettingService,
  ).sharePreview;

  const canPublishDoc = Boolean(useGuard("Doc_Publish", targetDocId));
  const published = useLiveData(shareInfo?.isShared$);
  const publishedMode = useLiveData(shareInfo?.sharedMode$);
  const isRevalidating = Boolean(useLiveData(shareInfo?.isRevalidating$));
  const workspacePubliclyReachable = useLiveData(
    publicationPreview.publiclyAccessible$,
  );
  const publicDeliveryEnabled = useLiveData(
    publicationPreview.publicDeliveryEnabled$,
  );
  const workspacePublic = useLiveData(publicationPreview.public$);
  const enableSharing = useLiveData(publicationPreview.enableSharing$);

  useEffect(() => {
    shareInfo?.revalidate();
    publicationPreview.revalidate();
  }, [publicationPreview, shareInfo, targetDocId]);

  const isPublicActive = Boolean(published && workspacePubliclyReachable);
  const isPublicationSuspended = Boolean(
    published && workspacePubliclyReachable !== true,
  );

  const statusLabel = !published
    ? copy["com.myoxus.share-menu.option.link.no-access"]()
    : isPublicationSuspended
      ? copy["com.myoxus.public-sharing.status.suspended"]()
      : publishedMode === PublicDocMode.Edgeless
        ? copy["com.myoxus.public-sharing.status.edgeless"]()
        : copy["com.myoxus.public-sharing.status.page"]();

  const canonicalUrl = serverBaseUrl
    ? canonicalPublicDocUrl({
        baseUrl: serverBaseUrl,
        docId: targetDocId,
        workspaceId: activeWorkspaceId,
      })
    : "";

  const suspendedMessage = isPublicationSuspended
    ? resolvePublicationBoundaryReason(copy, {
        enableSharing,
        publicDeliveryEnabled,
        workspacePublic,
      })
    : null;

  const rightControl = canPublishDoc ? (
    <UI.Menu
      contentOptions={{ align: "end", panelWidth: "comfortable" }}
      items={
        <PublicControlMenuItems
          allowEdgeless={allowEdgeless}
          disabled={!canPublishDoc}
          docId={targetDocId}
          source="share-menu"
        />
      }
      rootOptions={{
        onOpen: () => {
          track.$.sharePanel.$.openPublicShareControl({
            control: "share-menu",
          });
        },
      }}
    >
      <UI.MenuTrigger
        data-testid="share-link-menu-trigger"
        disabled={isRevalidating}
        loading={isRevalidating}
        variant="plain"
      >
        {statusLabel}
      </UI.MenuTrigger>
    </UI.Menu>
  ) : (
    <UI.MenuInlineText tone="disabled" truncate={false}>
      {statusLabel}
    </UI.MenuInlineText>
  );

  return (
    <UI.Stack data-myoxus-ui-role="share-menu-public-access" gap="xs">
      <UI.MenuDetailRow right={rightControl}>
        <UI.Group gap="xs" wrap="nowrap">
          {isPublicActive ? <GlobeIcon /> : <LockIcon />}
          <UI.MyoxusText typographySlot="body-small">
            {copy["com.myoxus.share-menu.option.link.label"]()}
          </UI.MyoxusText>
          {isPublicActive ? (
            <UI.Badge tone="success">
              {copy["com.myoxus.public-sharing.status.public"]()}
            </UI.Badge>
          ) : isPublicationSuspended ? (
            <UI.Badge tone="warning">
              {copy["com.myoxus.public-sharing.status.suspended"]()}
            </UI.Badge>
          ) : null}
        </UI.Group>
      </UI.MenuDetailRow>

      {isPublicActive && canonicalUrl ? (
        <UI.Group
          align="center"
          data-myoxus-ui-role="share-menu-public-url-bar"
          gap="xs"
          wrap="nowrap"
        >
          <UI.Box flex={1} miw={0}>
            <UI.Input
              aria-label={copy["com.myoxus.public-sharing.copy-url"]()}
              readOnly
              value={canonicalUrl}
            />
          </UI.Box>
          <UI.CopyButton timeout={2000} value={canonicalUrl}>
            {({ copied, copy: performCopy }) => (
              <UI.Button
                onClick={() => {
                  performCopy();
                  track.$.sharePanel.$.copyShareLink({
                    control: "share-menu",
                    type: "public",
                  });
                }}
                prefix={copied ? <CheckIcon /> : <CopyIcon />}
                size="large"
                variant="secondary"
              >
                {copied
                  ? copy["Copied link to clipboard"]()
                  : copy["com.myoxus.public-sharing.copy-url"]()}
              </UI.Button>
            )}
          </UI.CopyButton>
        </UI.Group>
      ) : null}

      {suspendedMessage ? (
        <UI.Alert
          color="myoxusWarning"
          title={copy["com.myoxus.public-sharing.status.suspended"]()}
        >
          {suspendedMessage}
        </UI.Alert>
      ) : null}
    </UI.Stack>
  );
}

/** Tab 2 body: strictly document export and print actions. */
export function ShareExportTab() {
  const copy = useI18n();
  const activeEditor = useService(EditorService).editor;
  const mermaidDiagramsService = useService(MermaidDiagramsService);
  const workspace = useService(WorkspaceService).workspace;
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const online = useSystemOnline();
  const docId = activeEditor.doc.virgultumDoc.id;
  const canRead = useGuard("Doc_Read", docId, { revalidate: "if-missing" });
  const editorMode = useLiveData(activeEditor.mode$);
  const isDiagramDocument = Boolean(
    useLiveData(mermaidDiagramsService.isDiagramDoc$(docId)),
  );
  const hasFrames =
    typeof activeEditor.doc.virgultumDoc.getBlocksByFlavour === "function"
      ? activeEditor.doc.virgultumDoc.getBlocksByFlavour("myoxus:frame")
          .length > 0
      : false;
  const exportActions = useExportPage();
  const isRemote = workspace.flavour !== "local";
  const officeBlockedReason =
    !isRemote || !server || !online
      ? copy["com.myoxus.export.office.unavailable"]()
      : canRead === false
        ? copy["com.myoxus.no-permission"]()
        : undefined;
  const pptxBlockedReason =
    !isRemote || !server || !online
      ? copy["com.myoxus.export.pptx.unavailable"]()
      : canRead === false
        ? copy["com.myoxus.no-permission"]()
        : undefined;

  if (BUILD_CONFIG.isMobileEdition) {
    return null;
  }

  return (
    <UI.Stack data-myoxus-ui-role="share-menu-export" gap="md">
      <UI.MenuSection>
        <UI.MyoxusText tone="secondary" typographySlot="body-small">
          {copy["com.myoxus.share-menu.ShareViaExportDescription"]()}
        </UI.MyoxusText>
        <UI.Stack gap="xs">
          <ExportMenuItems
            exportHandler={exportActions}
            hasFrames={hasFrames}
            isMermaidDiagram={isDiagramDocument}
            officeUnavailableReason={officeBlockedReason}
            pageMode={editorMode}
            pptxUnavailableReason={pptxBlockedReason}
          />
        </UI.Stack>
      </UI.MenuSection>

      {editorMode === "page" ? (
        <>
          <UI.Divider />
          <UI.MenuSection>
            <UI.MyoxusText tone="secondary" typographySlot="body-small">
              {copy["com.myoxus.share-menu.ShareViaPrintDescription"]()}
            </UI.MyoxusText>
            <UI.Stack gap="xs">
              <PrintMenuItems
                exportHandler={exportActions}
                isMermaidDiagram={isDiagramDocument}
                pageMode={editorMode}
              />
            </UI.Stack>
          </UI.MenuSection>
        </>
      ) : null}
    </UI.Stack>
  );
}

export { ShareExportTab as PublicAndExportTab };
