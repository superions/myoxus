// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { getDatabaseWorkspaceAvailability } from "@myoxus/core/modules/database/availability";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { TagService } from "@myoxus/core/modules/tag";
import { TagDetailHeader } from "@myoxus/core/modules/tag/view/tag-detail-header";
import { TagUsageList } from "@myoxus/core/modules/tag/view/tag-usage-list";
import {
  useIsActiveView,
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useServices } from "@myoxus/infra";
import { MyoxusText, PageContentRail, Stack } from "@myoxus/ui-facade";
import { useEffect } from "react";
import { useParams } from "react-router";

import { WorkbenchRouteNotFound } from "../../404";

function useTagDetailScope(tagId: string | undefined) {
  const active = useIsActiveView();
  const { globalContextService, tagService, workspaceService } = useServices({
    GlobalContextService,
    TagService,
    WorkspaceService,
  });

  const tagEntity = useLiveData(tagService.tagList.tagByTagId$(tagId));
  const rawName = useLiveData(tagEntity?.value$);
  const rawDescription = useLiveData(tagEntity?.description$);
  const catalog = useLiveData(tagService.tagList.catalogState$);

  useEffect(() => {
    if (!active || !tagEntity) return;
    const ctx = globalContextService.globalContext;
    ctx.tagId.set(tagEntity.id);
    ctx.isTag.set(true);
    return () => {
      ctx.tagId.set(null);
      ctx.isTag.set(false);
    };
  }, [active, globalContextService, tagEntity]);

  return {
    description: rawDescription?.trim() || null,
    missing: !tagId || (!tagEntity && catalog.status === "ready"),
    rawName,
    workspaceId: getDatabaseWorkspaceAvailability(workspaceService.workspace)
      .serverWorkspaceId,
  };
}

/** Desktop detail route displaying documents and database rows assigned to one tag. */
export function TagDetail(props: { tagId?: string }) {
  const translations = useI18n();
  const { description, missing, rawName, workspaceId } = useTagDetailScope(
    props.tagId,
  );

  if (missing || !props.tagId) {
    return <WorkbenchRouteNotFound />;
  }

  const resolvedTitle = rawName?.trim() || translations["Untitled"]();

  return (
    <>
      <ViewIcon icon="tag" />
      <ViewTitle title={resolvedTitle} />
      <ViewHeader>
        <TagDetailHeader tagId={props.tagId} title={resolvedTitle} />
      </ViewHeader>
      <ViewBody>
        <PageContentRail
          data-myoxus-ui-role="tag-detail-content-rail"
          scroll
          width="data"
        >
          <Stack>
            {description ? (
              <MyoxusText
                data-myoxus-ui-role="tag-detail-description"
                tone="secondary"
                typographySlot="body-small"
              >
                {description}
              </MyoxusText>
            ) : null}
            <TagUsageList tagId={props.tagId} workspaceId={workspaceId} />
          </Stack>
        </PageContentRail>
      </ViewBody>
    </>
  );
}

export function Component() {
  const params = useParams<{ tagId: string }>();
  return <TagDetail tagId={params.tagId} />;
}
