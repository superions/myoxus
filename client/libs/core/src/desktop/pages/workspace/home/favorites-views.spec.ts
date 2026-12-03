// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import {
  type DashboardFavoriteEntry,
  type DashboardFavoriteSources,
  projectDashboardFavorites,
} from "./favorites-views";

const baseFavorites: DashboardFavoriteEntry[] = [
  { id: "doc-beta", index: "a0", type: "doc" },
  { id: "doc-trashed", index: "a1", type: "doc" },
  { id: "db-10", index: "a2", type: "database" },
  { id: "col-1", index: "a3", type: "collection" },
  { id: "tag-alpha", index: "a4", type: "tag" },
  { id: "tag-archived", index: "a5", type: "tag" },
  { id: "folder-1", index: "a6", type: "folder" },
  { id: "doc-2", index: "a7", type: "doc" },
];

const baseSources: DashboardFavoriteSources = {
  collections: new Map([["col-1", { id: "col-1", name: "Gamma Collection" }]]),
  databases: new Map([
    [
      "db-10",
      {
        id: "db-10",
        title: "Sprint 10",
        updatedAt: "2026-07-12T10:00:00.000Z",
      },
    ],
  ]),
  docs: new Map([
    [
      "doc-beta",
      {
        createDate: Date.parse("2026-07-01T08:00:00.000Z"),
        id: "doc-beta",
        title: "Beta Notes",
        trash: false,
        updatedDate: Date.parse("2026-07-10T08:00:00.000Z"),
      },
    ],
    [
      "doc-trashed",
      {
        createDate: Date.parse("2026-07-15T08:00:00.000Z"),
        id: "doc-trashed",
        title: "Deleted Doc",
        trash: true,
      },
    ],
    [
      "doc-2",
      {
        createDate: Date.parse("2026-07-14T08:00:00.000Z"),
        id: "doc-2",
        title: "Sprint 2",
        trash: false,
      },
    ],
  ]),
  folders: new Map([["folder-1", { id: "folder-1", name: "Archive Folder" }]]),
  tags: new Map([
    [
      "tag-alpha",
      {
        archived: false,
        id: "tag-alpha",
        name: "Alpha Tag",
        updatedDate: new Date("2026-07-11T09:00:00.000Z"),
      },
    ],
    [
      "tag-archived",
      {
        archived: true,
        id: "tag-archived",
        name: "Hidden Tag",
        updatedDate: new Date("2026-07-20T09:00:00.000Z"),
      },
    ],
  ]),
};

describe("projectDashboardFavorites", () => {
  test("resolves all 5 favorite kinds with canonical routes and filters trashed/archived items", () => {
    const items = projectDashboardFavorites(baseFavorites, baseSources, {
      locale: "en-US",
      sort: "newest",
      untitled: "Untitled",
    });

    expect(items.map((item) => `${item.type}:${item.id}`)).toEqual([
      "doc:doc-2",
      "database:db-10",
      "tag:tag-alpha",
      "doc:doc-beta",
      "collection:col-1",
      "folder:folder-1",
    ]);
    expect(items.map((item) => item.route)).toEqual([
      "/doc-2",
      "/databases/db-10",
      "/tag/tag-alpha",
      "/doc-beta",
      "/all?collection=col-1",
      "/overview?folder=folder-1",
    ]);
  });

  test("sorts A–Z and Z–A with locale-aware numeric collation and deterministic tie-breaks", () => {
    const asc = projectDashboardFavorites(baseFavorites, baseSources, {
      locale: "en-US",
      sort: "title-asc",
      untitled: "Untitled",
    });
    expect(asc.map((item) => item.title)).toEqual([
      "Alpha Tag",
      "Archive Folder",
      "Beta Notes",
      "Gamma Collection",
      "Sprint 2",
      "Sprint 10",
    ]);

    const desc = projectDashboardFavorites(baseFavorites, baseSources, {
      locale: "en-US",
      sort: "title-desc",
      untitled: "Untitled",
    });
    expect(desc.map((item) => item.id)).toEqual(
      [...asc].reverse().map((item) => item.id),
    );
  });

  test("sorts oldest-first while keeping untimestamped items after timestamped items in reverse favorite index order", () => {
    const oldest = projectDashboardFavorites(baseFavorites, baseSources, {
      locale: "en-US",
      sort: "oldest",
      untitled: "Untitled",
    });
    expect(oldest.map((item) => `${item.type}:${item.id}`)).toEqual([
      "doc:doc-beta",
      "tag:tag-alpha",
      "database:db-10",
      "doc:doc-2",
      "folder:folder-1",
      "collection:col-1",
    ]);
  });

  test("breaks equal timestamps by favorite.index and falls back to untitled label", () => {
    const sameTime = Date.parse("2026-07-10T08:00:00.000Z");
    const favorites: DashboardFavoriteEntry[] = [
      { id: "doc-first", index: "a0", type: "doc" },
      { id: "doc-second", index: "a1", type: "doc" },
    ];
    const sources: DashboardFavoriteSources = {
      collections: new Map(),
      databases: new Map(),
      docs: new Map([
        [
          "doc-first",
          { id: "doc-first", title: "  ", trash: false, updatedDate: sameTime },
        ],
        [
          "doc-second",
          {
            id: "doc-second",
            title: "Second",
            trash: false,
            updatedDate: sameTime,
          },
        ],
      ]),
      folders: new Map(),
      tags: new Map(),
    };

    const newest = projectDashboardFavorites(favorites, sources, {
      locale: "en-US",
      sort: "newest",
      untitled: "Untitled",
    });
    expect(newest.map((item) => [item.id, item.title])).toEqual([
      ["doc-first", "Untitled"],
      ["doc-second", "Second"],
    ]);

    const oldest = projectDashboardFavorites(favorites, sources, {
      locale: "en-US",
      sort: "oldest",
      untitled: "Untitled",
    });
    expect(oldest.map((item) => item.id)).toEqual(["doc-second", "doc-first"]);
  });
});
