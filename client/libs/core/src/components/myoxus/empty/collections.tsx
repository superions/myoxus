import { getArtworkUrl } from "@myoxus/theme/artwork";
import { useCreateCollection } from "@myoxus/core/components/hooks/use-create-collection";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ViewLayersIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import { Button } from "@myoxus/ui-facade";
import { useCallback } from "react";

import {
  type WorkspaceEmptyStateProps,
  WorkspaceEmptySurface,
} from "./empty-surface";

export const EmptyCollections = (props: WorkspaceEmptyStateProps) => {
  const t = useI18n();
  const currentWorkspace = useService(WorkspaceService).workspace;

  const navigateHelper = useNavigateHelper();

  const showAction = true;

  const handleCollectionCreated = useCallback(
    (id: string) => navigateHelper.jumpToCollection(currentWorkspace.id, id),
    [currentWorkspace.id, navigateHelper],
  );
  const handleCreateCollection = useCreateCollection(handleCollectionCreated);

  return (
    <WorkspaceEmptySurface
      illustrationLight={getArtworkUrl("collections")}
      title={t["com.myoxus.collections.empty.message"]()}
      description={t["com.myoxus.collection.emptyCollectionDescription"]()}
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
      {...props}
    />
  );
};
