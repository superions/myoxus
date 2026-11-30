// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Collection } from "@myoxus/core/modules/collection";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { useI18n } from "@myoxus/i18n";
import { FilterIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import { Button } from "@myoxus/ui-facade";

import {
  type WorkspaceEmptyStateProps,
  WorkspaceEmptySurface,
} from "./empty-surface";

export type EmptyCollectionDetailProps = WorkspaceEmptyStateProps & {
  collection: Collection;
};

/** Empty state shown inside a collection view when no documents match its rules yet. */
export function EmptyCollectionDetail(props: EmptyCollectionDetailProps) {
  const { collection, ...surfaceProps } = props;
  const translations = useI18n();
  const dialogs = useService(WorkspaceDialogService);

  const editRulesButton = BUILD_CONFIG.isMobileEdition ? null : (
    <Button
      onClick={() =>
        dialogs.open("collection-editor", {
          collectionId: collection.id,
          mode: "rule",
        })
      }
      prefix={<FilterIcon />}
      size="large"
      variant="secondary"
    >
      {translations["com.myoxus.empty.collection-detail.action.add-rule"]()}
    </Button>
  );

  return (
    <WorkspaceEmptySurface
      action={editRulesButton}
      description={translations[
        "com.myoxus.empty.collection-detail.description"
      ]()}
      illustrationLight={getArtworkUrl("collections")}
      title={translations["com.myoxus.empty.collection-detail.title"]()}
      {...surfaceProps}
    />
  );
}
