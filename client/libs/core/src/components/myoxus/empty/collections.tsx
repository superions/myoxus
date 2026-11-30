// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useCreateCollection } from "@myoxus/core/components/hooks/use-create-collection";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ViewLayersIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import { Button } from "@myoxus/ui-facade";
import { useCallback } from "react";

import {
  type WorkspaceEmptyStateProps,
  WorkspaceEmptySurface,
} from "./empty-surface";

export type EmptyCollectionsProps = WorkspaceEmptyStateProps & {
  showAction?: boolean;
};

export const EmptyCollections = ({
  showAction = true,
  ...props
}: EmptyCollectionsProps) => {
  const t = useI18n();
  const currentWorkspace = useService(WorkspaceService).workspace;

  const navigateHelper = useNavigateHelper();

  const handleCollectionCreated = useCallback(
    (id: string) => navigateHelper.jumpToCollection(currentWorkspace.id, id),
    [currentWorkspace.id, navigateHelper],
  );
  const handleCreateCollection = useCreateCollection(handleCollectionCreated);

  return (
    <WorkspaceEmptySurface
      action={
        showAction ? (
          <Button
            onClick={handleCreateCollection}
            prefix={<ViewLayersIcon />}
            size="large"
            variant="primary"
          >
            {t["com.myoxus.empty.collections.action.new-collection"]()}
          </Button>
        ) : null
      }
      description={t["com.myoxus.collection.emptyCollectionDescription"]()}
      illustrationLight={getArtworkUrl("collections")}
      title={t["com.myoxus.collections.empty.message"]()}
      {...props}
    />
  );
};
