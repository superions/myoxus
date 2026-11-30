// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Framework } from "@myoxus/infra";

import { CollectionService } from "../collection";
import { WorkspaceDialogService } from "../dialogs";
import { DocsService } from "../doc";
import { DocDisplayMetaService } from "../doc-display-meta";
import { DocsSearchService } from "../docs-search";
import { FavoriteService } from "../favorite";
import { GlobalContextService } from "../global-context";
import { JournalService } from "../journal";
import { WorkspaceServerService } from "../server";
import { TagService } from "../tag";
import { WorkbenchService } from "../workbench";
import {
  WorkspaceLocalState,
  WorkspaceScope,
  WorkspaceService,
} from "../workspace";
import {
  CMDKQuickSearchService,
  QuickSearch,
  QuickSearchService,
} from "./engine";
import { DatabaseRowsQuickSearchSession } from "./impls/database-rows";
import { DatabasesQuickSearchSession } from "./impls/databases";
import { FavoritesQuickSearchSession } from "./impls/favorites";
import { RecentTargetsQuickSearchSession } from "./impls/recent-targets";
import { RecentWorkspaceItemsService } from "./services/recent-workspace-items";
import {
  CollectionsQuickSearchSession,
  CommandsQuickSearchSession,
  CreationQuickSearchSession,
  DocsQuickSearchSession,
  ExternalLinksQuickSearchSession,
  JournalsQuickSearchSession,
  LinksQuickSearchSession,
  RecentDocsQuickSearchSession,
  TagsQuickSearchSession,
} from "./sources";

type EntityRegistration = readonly [entityClass: any, dependencies?: any[]];

const WORKSPACE_SEARCH_ENTITIES: readonly EntityRegistration[] = [
  [QuickSearch],
  [CreationQuickSearchSession],
  [CollectionsQuickSearchSession, [CollectionService]],
  [CommandsQuickSearchSession, [GlobalContextService]],
  [TagsQuickSearchSession, [TagService]],
  [ExternalLinksQuickSearchSession, [WorkspaceService]],
  [
    JournalsQuickSearchSession,
    [JournalService, WorkspaceDialogService, DocDisplayMetaService],
  ],
  [
    RecentDocsQuickSearchSession,
    [RecentWorkspaceItemsService, DocDisplayMetaService],
  ],
  [DatabasesQuickSearchSession, [WorkspaceService, WorkspaceServerService]],
  [DatabaseRowsQuickSearchSession, [WorkspaceService, WorkspaceServerService]],
  [
    LinksQuickSearchSession,
    [WorkspaceService, DocsService, DocDisplayMetaService],
  ],
  [
    DocsQuickSearchSession,
    [WorkspaceService, DocsSearchService, DocsService, DocDisplayMetaService],
  ],
  [
    RecentTargetsQuickSearchSession,
    [
      RecentWorkspaceItemsService,
      DocsService,
      DocDisplayMetaService,
      WorkspaceService,
      WorkspaceServerService,
    ],
  ],
  [
    FavoritesQuickSearchSession,
    [
      FavoriteService,
      DocsService,
      DocDisplayMetaService,
      CollectionService,
      TagService,
      WorkspaceService,
      WorkspaceServerService,
    ],
  ],
];

/** Registers all workspace-scoped quick search services and declarative source sessions. */
export function configureQuickSearchModule(framework: Framework) {
  const scope = framework.scope(WorkspaceScope);
  scope.service(QuickSearchService);
  scope.service(RecentWorkspaceItemsService, [
    WorkspaceLocalState,
    DocsService,
  ]);
  scope.service(CMDKQuickSearchService, [
    QuickSearchService,
    WorkbenchService,
    DocsService,
    WorkspaceService,
  ]);
  for (const [sessionClass, dependencies] of WORKSPACE_SEARCH_ENTITIES) {
    if (dependencies) {
      scope.entity(sessionClass, dependencies);
    } else {
      scope.entity(sessionClass);
    }
  }
}
