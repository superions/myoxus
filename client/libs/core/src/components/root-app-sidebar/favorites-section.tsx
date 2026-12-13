// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { CollectionService } from "@myoxus/core/modules/collection";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { FavoriteService } from "@myoxus/core/modules/favorite";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { GlobalState } from "@myoxus/core/modules/storage";
import {
  TagService,
  workspaceTagColorRoleOrGrey,
} from "@myoxus/core/modules/tag";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import {
  CollectionsIcon,
  FavoritedIcon,
  FolderIcon,
  SplitViewIcon,
} from "@myoxus/icons/react";
import { useFramework, useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  MenuItem,
  SidebarNavSection,
  SidebarNavSectionBody,
  SidebarNavSectionHeading,
  StructureTreeColorIcon,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useState } from "react";

import type {
  NodeOperation,
  StructureTreeNodeIcon,
} from "../structure-tree/tree-model";
import {
  StructureTreeNode,
  StructureTreeRoot,
} from "../structure-tree/tree-row";

const FAVORITES_SECTION_EXPANDED_KEY = "sidebar:section:favorites:expanded";

const CollectionFavoriteIcon: StructureTreeNodeIcon = ({ className }) => (
  <CollectionsIcon className={className} />
);

const FolderFavoriteIcon: StructureTreeNodeIcon = ({ className }) => (
  <FolderIcon className={className} />
);

function FavoriteDocRow({ docId }: { docId: string }) {
  const t = useI18n();
  const docsService = useServiceOptional(DocsService);
  const docDisplayMetaService = useServiceOptional(DocDisplayMetaService);
  const favoriteService = useServiceOptional(FavoriteService);
  const globalContextService = useServiceOptional(GlobalContextService);
  const workbenchService = useServiceOptional(WorkbenchService);

  const doc = useLiveData(docsService?.list.doc$(docId));
  const trashed = useLiveData(doc?.trash$);
  const docKind = useLiveData(doc?.docKind$);
  const title = useLiveData(docDisplayMetaService?.title$(docId)) ?? "";
  const DocIcon = useLiveData(docDisplayMetaService?.icon$(docId));
  const active =
    useLiveData(globalContextService?.globalContext.docId.$) === docId;

  const RenderedIcon = useMemo<StructureTreeNodeIcon>(
    () =>
      function FavoriteDocIcon({ className }) {
        return DocIcon ? <DocIcon className={className} /> : null;
      },
    [DocIcon],
  );

  const operations = useMemo<NodeOperation[]>(
    () => [
      {
        index: 0,
        view: (
          <>
            {workbenchService ? (
              <MenuItem
                prefixIcon={<SplitViewIcon />}
                onSelect={() =>
                  workbenchService.workbench.openDoc(docId, { at: "beside" })
                }
              >
                {t["com.myoxus.workbench.split-view.page-menu-open"]()}
              </MenuItem>
            ) : null}
            {favoriteService ? (
              <MenuItem
                prefixIcon={<FavoritedIcon />}
                onSelect={() =>
                  favoriteService.favoriteList.remove("doc", docId)
                }
              >
                {t["com.myoxus.favoritePageOperation.remove"]()}
              </MenuItem>
            ) : null}
          </>
        ),
      },
    ],
    [docId, favoriteService, t, workbenchService],
  );

  if (!doc || trashed || (docKind !== undefined && docKind !== "content"))
    return null;

  return (
    <StructureTreeNode
      name={title}
      icon={RenderedIcon}
      to={`/${docId}`}
      active={active}
      collapsed
      collapsible={false}
      hoverPreviewDocId={docId}
      operations={operations}
      data-testid={`sidebar-favorite-doc-${docId}`}
    />
  );
}

function FavoriteCollectionRow({ collectionId }: { collectionId: string }) {
  const t = useI18n();
  const collectionService = useServiceOptional(CollectionService);
  const favoriteService = useServiceOptional(FavoriteService);
  const workbenchService = useServiceOptional(WorkbenchService);
  const location = useLiveData(workbenchService?.workbench.location$);
  const collection = useLiveData(collectionService?.collection$(collectionId));
  const name = useLiveData(collection?.name$);

  const operations = useMemo<NodeOperation[]>(
    () => [
      {
        index: 0,
        view: (
          <>
            {workbenchService ? (
              <MenuItem
                prefixIcon={<SplitViewIcon />}
                onSelect={() =>
                  workbenchService.workbench.openCollection(collectionId, {
                    at: "beside",
                  })
                }
              >
                {t["com.myoxus.workbench.split-view.page-menu-open"]()}
              </MenuItem>
            ) : null}
            {favoriteService ? (
              <MenuItem
                prefixIcon={<FavoritedIcon />}
                onSelect={() =>
                  favoriteService.favoriteList.remove(
                    "collection",
                    collectionId,
                  )
                }
              >
                {t["com.myoxus.favoritePageOperation.remove"]()}
              </MenuItem>
            ) : null}
          </>
        ),
      },
    ],
    [collectionId, favoriteService, t, workbenchService],
  );

  if (!collection) return null;

  return (
    <StructureTreeNode
      name={name || t["Untitled"]()}
      icon={CollectionFavoriteIcon}
      to={`/collection/${collectionId}`}
      active={location?.pathname === `/collection/${collectionId}`}
      collapsed
      collapsible={false}
      operations={operations}
      data-testid={`sidebar-favorite-collection-${collectionId}`}
    />
  );
}

function FavoriteTagRow({ tagId }: { tagId: string }) {
  const t = useI18n();
  const tagService = useServiceOptional(TagService);
  const favoriteService = useServiceOptional(FavoriteService);
  const workbenchService = useServiceOptional(WorkbenchService);
  const location = useLiveData(workbenchService?.workbench.location$);
  const tag = useLiveData(tagService?.tagList.tagByTagId$(tagId));
  const name = useLiveData(tag?.value$);
  const color = useLiveData(tag?.color$);
  const archived = useLiveData(tag?.archived$);

  const TagColorIcon = useMemo<StructureTreeNodeIcon>(
    () =>
      function FavoriteTagColorIcon() {
        return (
          <StructureTreeColorIcon color={workspaceTagColorRoleOrGrey(color)} />
        );
      },
    [color],
  );

  const operations = useMemo<NodeOperation[]>(
    () => [
      {
        index: 0,
        view: (
          <>
            {workbenchService ? (
              <MenuItem
                prefixIcon={<SplitViewIcon />}
                onSelect={() =>
                  workbenchService.workbench.openTag(tagId, { at: "beside" })
                }
              >
                {t["com.myoxus.workbench.split-view.page-menu-open"]()}
              </MenuItem>
            ) : null}
            {favoriteService ? (
              <MenuItem
                prefixIcon={<FavoritedIcon />}
                onSelect={() =>
                  favoriteService.favoriteList.remove("tag", tagId)
                }
              >
                {t["com.myoxus.favoritePageOperation.remove"]()}
              </MenuItem>
            ) : null}
          </>
        ),
      },
    ],
    [favoriteService, t, tagId, workbenchService],
  );

  if (!tag || archived) return null;

  return (
    <StructureTreeNode
      name={name || t["Untitled"]()}
      icon={TagColorIcon}
      to={`/tag/${tagId}`}
      active={location?.pathname === `/tag/${tagId}`}
      collapsed
      collapsible={false}
      operations={operations}
      data-testid={`sidebar-favorite-tag-${tagId}`}
    />
  );
}

function FavoriteFolderRow({ folderId }: { folderId: string }) {
  const t = useI18n();
  const organizeService = useServiceOptional(OrganizeService);
  const favoriteService = useServiceOptional(FavoriteService);
  const workbenchService = useServiceOptional(WorkbenchService);
  const location = useLiveData(workbenchService?.workbench.location$);
  const folder = useLiveData(organizeService?.folderTree.folderNode$(folderId));
  const name = useLiveData(folder?.name$);

  const operations = useMemo<NodeOperation[]>(
    () =>
      favoriteService
        ? [
            {
              index: 0,
              view: (
                <MenuItem
                  prefixIcon={<FavoritedIcon />}
                  onSelect={() =>
                    favoriteService.favoriteList.remove("folder", folderId)
                  }
                >
                  {t["com.myoxus.favoritePageOperation.remove"]()}
                </MenuItem>
              ),
            },
          ]
        : [],
    [favoriteService, folderId, t],
  );

  if (!folder) return null;

  const folderTo = `/overview?${new URLSearchParams({ folder: folderId })}`;
  const isActive =
    location?.pathname === "/overview" &&
    new URLSearchParams(location.search).get("folder") === folderId;

  return (
    <StructureTreeNode
      name={name || t["Untitled"]()}
      icon={FolderFavoriteIcon}
      to={folderTo}
      active={isActive}
      collapsed
      collapsible={false}
      operations={operations}
      data-testid={`sidebar-favorite-folder-${folderId}`}
    />
  );
}

/**
 * Collapsible Bookmarks / Favorites section in the persistent left sidebar.
 * Mirrors Obsidian's Bookmarks pane while reusing Myoxus's FavoriteService,
 * Hover Page Preview, and Split View actions. Hidden cleanly when empty.
 */
export function FavoritesSidebarSection({
  expanded: controlledExpanded,
  onToggle: controlledToggle,
}: {
  expanded?: boolean;
  onToggle?: () => void;
} = {}) {
  const t = useI18n();
  const framework = useFramework();
  const favoriteService = useServiceOptional(FavoriteService);
  const docsService = useServiceOptional(DocsService);
  const globalState = useMemo(
    () => framework.getOptional(GlobalState) ?? null,
    [framework],
  );
  const isControlled = controlledExpanded !== undefined;

  const [uncontrolledExpanded, setUncontrolledExpanded] = useState(
    () => globalState?.get<boolean>(FAVORITES_SECTION_EXPANDED_KEY) ?? true,
  );
  useEffect(() => {
    if (isControlled || !globalState) return;
    const subscription = globalState
      .watch<boolean>(FAVORITES_SECTION_EXPANDED_KEY)
      .subscribe((value) => {
        setUncontrolledExpanded(value ?? true);
      });
    return () => subscription.unsubscribe();
  }, [globalState, isControlled]);

  const expanded = isControlled ? controlledExpanded : uncontrolledExpanded;
  const toggleExpanded = useCallback(() => {
    if (controlledToggle) {
      controlledToggle();
      return;
    }
    const next = !uncontrolledExpanded;
    setUncontrolledExpanded(next);
    globalState?.set(FAVORITES_SECTION_EXPANDED_KEY, next);
  }, [controlledToggle, globalState, uncontrolledExpanded]);

  const favorites = useLiveData(favoriteService?.favoriteList.sortedList$);
  const docs = useLiveData(docsService?.list.docs$);

  const visibleFavorites = useMemo(() => {
    if (!favorites || favorites.length === 0) return [];
    const activeDocIds = new Set(
      (docs ?? []).filter((d) => !d.trash$.value).map((d) => d.id),
    );
    return favorites.filter((fav) => {
      if (fav.type === "doc") return activeDocIds.has(fav.id);
      return (
        fav.type === "collection" || fav.type === "tag" || fav.type === "folder"
      );
    });
  }, [docs, favorites]);

  if (visibleFavorites.length === 0) return null;

  return (
    <SidebarNavSection
      data-myoxus-ui-role="sidebar-favorites-section"
      data-testid="sidebar-favorites-section"
      scrollable={expanded}
    >
      <SidebarNavSectionHeading expanded={expanded} onToggle={toggleExpanded}>
        {t["Favorites"]()}
      </SidebarNavSectionHeading>
      <SidebarNavSectionBody expanded={expanded} scrollable>
        <StructureTreeRoot density="compact">
          {visibleFavorites.map((fav) => {
            if (fav.type === "doc") {
              return <FavoriteDocRow key={`doc:${fav.id}`} docId={fav.id} />;
            }
            if (fav.type === "collection") {
              return (
                <FavoriteCollectionRow
                  key={`collection:${fav.id}`}
                  collectionId={fav.id}
                />
              );
            }
            if (fav.type === "tag") {
              return <FavoriteTagRow key={`tag:${fav.id}`} tagId={fav.id} />;
            }
            if (fav.type === "folder") {
              return (
                <FavoriteFolderRow key={`folder:${fav.id}`} folderId={fav.id} />
              );
            }
            return null;
          })}
        </StructureTreeRoot>
      </SidebarNavSectionBody>
    </SidebarNavSection>
  );
}
