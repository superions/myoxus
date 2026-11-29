// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useExportPage } from "@myoxus/core/components/hooks/myoxus/use-export-page";
import {
  ExportMenuItems,
  PrintMenuItems,
} from "@myoxus/core/components/page-list/export-menu";
import { DocService } from "@myoxus/core/modules/doc";
import { EditorService } from "@myoxus/core/modules/editor";
import { ServerService } from "@myoxus/core/modules/server";
import { ShareInfoService } from "@myoxus/core/modules/share-doc";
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

/** Tab 2 body: canonical public link controls, one-click CopyButton, and document export/print items. */
export function PublicAndExportTab({
  currentPage,
  isCloudWorkspace,
}: {
  currentPage: Store;
  isCloudWorkspace: boolean;
}) {
  const copy = useI18n();
  const docRecord = useService(DocService).doc;
  const activeEditor = useService(EditorService).editor;
  const serverBaseUrl = useService(ServerService).server.baseUrl;
  const shareInfo = useService(ShareInfoService).shareInfo;
  const activeWorkspaceId = useService(WorkspaceService).workspace.id;
  const publicationPreview = useService(
    WorkspaceShareSettingService,
  ).sharePreview;

  const canPublishDoc = Boolean(useGuard("Doc_Publish", currentPage.id));
  const editorMode = useLiveData(activeEditor.mode$);
  const metadata = useLiveData(docRecord.meta$);
  const isDiagramDocument =
    metadata.diagramFormat === "mermaid" || metadata.diagramFormat === "bpmn";

  const published = useLiveData(shareInfo.isShared$);
  const publishedMode = useLiveData(shareInfo.sharedMode$);
  const workspacePubliclyReachable = useLiveData(
    publicationPreview.publiclyAccessible$,
  );
  const exportActions = useExportPage();

  useEffect(() => {
    if (!isCloudWorkspace) return;
    shareInfo.revalidate();
    publicationPreview.revalidate();
  }, [currentPage.id, isCloudWorkspace, publicationPreview, shareInfo]);

  const canonicalUrl =
    isCloudWorkspace && serverBaseUrl
      ? canonicalPublicDocUrl({
          baseUrl: serverBaseUrl,
          docId: currentPage.id,
          workspaceId: activeWorkspaceId,
        })
      : "";

  const publishStatusText = published
    ? publishedMode === PublicDocMode.Edgeless
      ? copy["com.myoxus.public-sharing.publish-edgeless"]()
      : copy["com.myoxus.public-sharing.publish-page"]()
    : copy["com.myoxus.public-sharing.revoke"]();

  return (
    <UI.Stack data-myoxus-ui-role="share-menu-export" gap="md">
      {isCloudWorkspace ? (
        <UI.MenuSection>
          <UI.MenuSectionLabel>
            {copy["com.myoxus.share-menu.option.link.label"]()}
          </UI.MenuSectionLabel>
          <UI.MenuDetailRow>
            <UI.Group gap="xs" wrap="nowrap">
              {published ? <GlobeIcon /> : <LockIcon />}
              <UI.MyoxusText typographySlot="body-small">
                {publishStatusText}
              </UI.MyoxusText>
              {published ? (
                <UI.Badge
                  tone={workspacePubliclyReachable ? "success" : "warning"}
                >
                  {copy["com.myoxus.public-sharing.status.public"]()}
                </UI.Badge>
              ) : null}
            </UI.Group>
            <UI.Menu
              items={
                <UI.MenuPanel>
                  <PublicControlMenuItems
                    disabled={!canPublishDoc}
                    source="share-menu"
                  />
                </UI.MenuPanel>
              }
            >
              <UI.MenuTrigger
                data-testid="share-link-menu-trigger"
                variant="secondary"
              >
                {publishStatusText}
              </UI.MenuTrigger>
            </UI.Menu>
          </UI.MenuDetailRow>

          {published && workspacePubliclyReachable && canonicalUrl ? (
            <UI.Group justify="space-between" pt="xs" wrap="wrap">
              <UI.MyoxusText
                lineClamp={1}
                tone="secondary"
                typographySlot="caption"
              >
                {canonicalUrl}
              </UI.MyoxusText>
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
                    variant="secondary"
                  >
                    {copied
                      ? copy["Copied link to clipboard"]()
                      : copy["com.myoxus.share-menu.copy"]()}
                  </UI.Button>
                )}
              </UI.CopyButton>
            </UI.Group>
          ) : null}

          {published && workspacePubliclyReachable === false ? (
            <UI.Alert
              title={copy["com.myoxus.public-sharing.unavailable.title"]()}
            >
              {copy["com.myoxus.public-sharing.unavailable.message"]()}
            </UI.Alert>
          ) : null}
        </UI.MenuSection>
      ) : null}

      {!BUILD_CONFIG.isMobileEdition ? (
        <>
          {isCloudWorkspace ? <UI.Divider /> : null}
          <UI.MenuSection>
            <UI.MenuSectionLabel>{copy["Export"]()}</UI.MenuSectionLabel>
            <UI.Stack gap={4}>
              <ExportMenuItems
                exportHandler={exportActions}
                isMermaidDiagram={isDiagramDocument}
                pageMode={editorMode}
              />
              {editorMode === "page" ? (
                <PrintMenuItems
                  exportHandler={exportActions}
                  isMermaidDiagram={isDiagramDocument}
                  pageMode={editorMode}
                />
              ) : null}
            </UI.Stack>
          </UI.MenuSection>
        </>
      ) : null}
    </UI.Stack>
  );
}
