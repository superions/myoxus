// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useCreateCollection } from "@myoxus/core/components/hooks/use-create-collection";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { CollectionList } from "@myoxus/core/components/page-list";
import { CollectionService } from "@myoxus/core/modules/collection";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import {
  useIsActiveView,
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { PlusIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import {
  Button,
  EmptyState,
  ListViewToolbar,
  PageContentRail,
  SearchInput,
  Select,
  ThemedImg,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitle,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useState } from "react";

import { EmptyCollectionList } from "../workspace-list-empty";

type CollectionCatalogSort = "name-asc" | "name-desc";

/** Header for the `/collection` catalog route with primary create action. */
export function AllCollectionHeader({
  onCreateCollection,
}: {
  onCreateCollection: () => void;
}) {
  const i18n = useI18n();
  return (
    <WorkbenchHeaderFrame
      data-myoxus-ui-role="all-collections-header-frame"
      right={
        <Button
          data-testid="create-collection-header-button"
          onClick={onCreateCollection}
          prefix={<PlusIcon />}
          variant="primary"
        >
          {i18n["com.myoxus.collections.empty.new-collection-button"]()}
        </Button>
      }
      title={
        <WorkbenchHeaderTitle>{i18n["Collections"]()}</WorkbenchHeaderTitle>
      }
    />
  );
}

/** Workspace collections catalog page with search, sorting, and unified empty states. */
export function AllCollection() {
  const i18n = useI18n();
  const isActiveView = useIsActiveView();
  const globalContext = useService(GlobalContextService).globalContext;
  const workspace = useService(WorkspaceService).workspace;
  const collectionService = useService(CollectionService);
  const collectionEntries = useLiveData(
    useMemo(
      () =>
        LiveData.computed((get) =>
          Array.from(get(collectionService.collections$).values()).map(
            (collection) => ({
              collection,
              name: get(collection.name$)?.trim() ?? "",
            }),
          ),
        ),
      [collectionService],
    ),
  );
  const navigator = useNavigateHelper();

  const [query, setQuery] = useState("");
  const [sortOrder, setSortOrder] = useState<CollectionCatalogSort>("name-asc");

  useEffect(() => {
    if (!isActiveView) return;
    globalContext.isAllDocs.set(false);
    globalContext.isCollection.set(false);
    globalContext.isTag.set(false);
    globalContext.isTrash.set(false);
  }, [globalContext, isActiveView]);

  const openCreatedCollection = useCallback(
    (collectionId: string) => {
      navigator.jumpToCollection(workspace.id, collectionId);
    },
    [navigator, workspace.id],
  );
  const createCollection = useCreateCollection(openCreatedCollection);

  const untitled = i18n["Untitled"]();
  const visibleCollections = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    const resolveName = (entry: (typeof collectionEntries)[number]) =>
      entry.name || untitled;
    const matched = needle
      ? collectionEntries.filter((entry) =>
          resolveName(entry).toLocaleLowerCase().includes(needle),
        )
      : [...collectionEntries];

    matched.sort((left, right) => {
      const cmp = resolveName(left).localeCompare(
        resolveName(right),
        i18n.language,
        {
          sensitivity: "base",
        },
      );
      if (cmp !== 0) {
        return sortOrder === "name-desc" ? -cmp : cmp;
      }
      return left.collection.id.localeCompare(right.collection.id);
    });
    return matched.map((entry) => entry.collection);
  }, [collectionEntries, i18n.language, query, sortOrder, untitled]);

  const sortOptions = useMemo(
    () => [
      {
        label: i18n["com.myoxus.tags.catalog.sort.name-asc"](),
        value: "name-asc",
      },
      {
        label: i18n["com.myoxus.tags.catalog.sort.name-desc"](),
        value: "name-desc",
      },
    ],
    [i18n],
  );

  return (
    <>
      <ViewTitle title={i18n["Collections"]()} />
      <ViewIcon icon="collection" />
      <ViewHeader>
        <AllCollectionHeader onCreateCollection={createCollection} />
      </ViewHeader>
      <ViewBody>
        <PageContentRail
          data-myoxus-ui-role="all-collections-content-rail"
          fill
          scroll
          spacious
          width="wide"
        >
          {collectionEntries.length === 0 ? (
            <EmptyCollectionList heading={null} showAction={false} />
          ) : (
            <>
              <ListViewToolbar
                search={
                  <SearchInput
                    aria-label={i18n["com.myoxus.common.search"]()}
                    onChange={setQuery}
                    placeholder={i18n["com.myoxus.common.search"]()}
                    value={query}
                  />
                }
                sort={
                  <Select
                    aria-label={i18n["com.myoxus.database.index.sort.label"]()}
                    data={sortOptions}
                    onChange={(next) => {
                      if (next === "name-asc" || next === "name-desc") {
                        setSortOrder(next);
                      }
                    }}
                    value={sortOrder}
                  />
                }
              />
              {visibleCollections.length > 0 ? (
                <CollectionList collections={visibleCollections} />
              ) : (
                <EmptyState
                  cta={
                    <Button onClick={() => setQuery("")} variant="secondary">
                      {i18n["com.myoxus.database.view.clear-search"]()}
                    </Button>
                  }
                  description={i18n[
                    "com.myoxus.database.index.no-results-description"
                  ]()}
                  media={
                    <ThemedImg
                      alt=""
                      fluid
                      lightSrc={getArtworkUrl("search")}
                    />
                  }
                  title={i18n["com.myoxus.cmdk.no-results"]()}
                />
              )}
            </>
          )}
        </PageContentRail>
      </ViewBody>
    </>
  );
}

export const Component = () => {
  return <AllCollection />;
};
