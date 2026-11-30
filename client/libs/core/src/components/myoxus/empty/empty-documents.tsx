// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useWorkspaceTagCommands } from "@myoxus/core/components/tags";
import { usePageHelper } from "@myoxus/core/editor/virgultum/page-list/utils";
import { TagService } from "@myoxus/core/modules/tag";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import { AllDocsIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import { Button } from "@myoxus/ui-facade";
import { type MouseEvent, useCallback } from "react";

import {
  WorkspaceEmptySurface,
  type WorkspaceEmptyStateProps,
} from "./empty-surface";

export type EmptyDocsVariant = "all" | "trash" | "shared" | "tag";

export interface EmptyDocsProps extends WorkspaceEmptyStateProps {
  type?: EmptyDocsVariant;
  tagId?: string;
  allowCreate?: boolean;
}

const EMPTY_DOC_COPY: Record<
  EmptyDocsVariant,
  {
    artwork: "documents";
    titleKey: "com.myoxus.empty.docs.title";
    descriptionKey:
      | "com.myoxus.empty.docs.all-description"
      | "com.myoxus.empty.docs.trash-description";
  }
> = {
  all: {
    artwork: "documents",
    descriptionKey: "com.myoxus.empty.docs.all-description",
    titleKey: "com.myoxus.empty.docs.title",
  },
  shared: {
    artwork: "documents",
    descriptionKey: "com.myoxus.empty.docs.all-description",
    titleKey: "com.myoxus.empty.docs.title",
  },
  tag: {
    artwork: "documents",
    descriptionKey: "com.myoxus.empty.docs.all-description",
    titleKey: "com.myoxus.empty.docs.title",
  },
  trash: {
    artwork: "documents",
    descriptionKey: "com.myoxus.empty.docs.trash-description",
    titleKey: "com.myoxus.empty.docs.title",
  },
};

/** Empty state for workspace document lists with optional document creation action. */
export function EmptyDocs({
  allowCreate = true,
  tagId,
  type = "all",
  ...rest
}: EmptyDocsProps) {
  const i18n = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const tagService = useService(TagService);
  const tagCommands = useWorkspaceTagCommands();
  const pageHelper = usePageHelper(workspace.docCollection);
  const canCreateDoc = useGuard("Workspace_CreateDoc");

  const tag = useLiveData(tagService.tagList.tagByTagId$(tagId));
  const tagArchived = useLiveData(tag?.archived$);
  const catalogState = useLiveData(tagService.tagList.catalogState$);
  const canAssignTag =
    !tagId || (catalogState.status === "ready" && Boolean(tag) && !tagArchived);

  const handleCreateDoc = useCallback(
    async (event: MouseEvent) => {
      if (!canAssignTag) return;
      const created = pageHelper.createPage(undefined, {
        at: inferOpenMode(event),
      });
      if (tag) {
        try {
          await tag.tag(created.id);
        } catch (error) {
          tagCommands.reportError(error);
        }
      }
    },
    [canAssignTag, pageHelper, tag, tagCommands],
  );

  const spec = EMPTY_DOC_COPY[type] ?? EMPTY_DOC_COPY.all;
  const showCreateButton = allowCreate && type !== "trash" && canCreateDoc;

  return (
    <WorkspaceEmptySurface
      action={
        showCreateButton ? (
          <Button
            disabled={!canAssignTag}
            onClick={(event) => {
              void handleCreateDoc(event);
            }}
            prefix={<AllDocsIcon />}
            size="large"
            variant="primary"
          >
            {i18n["com.myoxus.empty.docs.action.new-doc"]()}
          </Button>
        ) : null
      }
      description={
        spec.descriptionKey ? i18n[spec.descriptionKey]() : undefined
      }
      illustrationLight={getArtworkUrl(spec.artwork)}
      title={i18n[spec.titleKey]()}
      {...rest}
    />
  );
}
