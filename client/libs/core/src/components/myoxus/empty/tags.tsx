import { getArtworkUrl } from "@myoxus/theme/artwork";
import { useI18n } from "@myoxus/i18n";

import {
  type WorkspaceEmptyStateProps,
  WorkspaceEmptySurface,
} from "./empty-surface";

export const EmptyTags = (props: WorkspaceEmptyStateProps) => {
  const t = useI18n();

  return (
    <WorkspaceEmptySurface
      illustrationLight={getArtworkUrl("tags")}
      title={t["com.myoxus.empty.tags.title"]()}
      description={t["com.myoxus.empty.tags.description"]()}
      {...props}
    />
  );
};
