// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { usePageHelper } from "@myoxus/core/editor/virgultum/page-list/utils";
import { TagService } from "@myoxus/core/modules/tag";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { PlusIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import { Button } from "@myoxus/ui-facade";
import { useCallback } from "react";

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
    titleKey:
      | "com.myoxus.empty.docs.all-pages"
      | "com.myoxus.empty.docs.trash"
      | "com.myoxus.empty.docs.shared"
      | "com.myoxus.empty.docs.tag";
    descriptionKey?:
      | "com.myoxus.empty.docs.all-pages-description"
      | "com.myoxus.empty.docs.trash-description"
      | "com.myoxus.empty.docs.shared-description";
  }
> = {
  all: {
    artwork: "documents",
    descriptionKey: "com.myoxus.empty.docs.all-pages-description",
    titleKey: "com.myoxus.empty.docs.all-pages",
  },
  shared: {
    artwork: "documents",
    descriptionKey: "com.myoxus.empty.docs.shared-description",
    titleKey: "com.myoxus.empty.docs.shared",
  },
  tag: {
    artwork: "documents",
    titleKey: "com.myoxus.empty.docs.tag",
  },
  trash: {
    artwork: "documents",
    descriptionKey: "com.myoxus.empty.docs.trash-description",
    titleKey: "com.myoxus.empty.docs.trash",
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
  const pageHelper = usePageHelper(workspace.docCollection);
  const canCreateDoc = useGuard("Workspace_CreateDoc");

  const handleCreateDoc = useCallback(() => {
    const created = pageHelper.createPage();
    if (tagId) {
      void tagService.tagList.setPageTags(created.id, [tagId]);
    }
  }, [pageHelper, tagId, tagService]);

  const spec = EMPTY_DOC_COPY[type] ?? EMPTY_DOC_COPY.all;
  const showCreateButton = allowCreate && type !== "trash" && canCreateDoc;

  return (
    <WorkspaceEmptySurface
      action={
        showCreateButton ? (
          <Button
            onClick={handleCreateDoc}
            prefix={<PlusIcon />}
            size="large"
            variant="primary"
          >
            {i18n["com.myoxus.empty.docs.action.new-page"]()}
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
