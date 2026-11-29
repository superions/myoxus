// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Framework, MemoryMemento } from "@myoxus/infra";
import { describe, expect, test } from "vitest";

import { GlobalState } from "../storage";
import { AppSidebarService, configureAppSidebarModule } from "./index";

function createTestSidebarService() {
  const framework = new Framework();
  const backingStore = new MemoryMemento();
  framework.impl(GlobalState, backingStore);
  configureAppSidebarModule(framework);
  const provider = framework.provider();
  return {
    backingStore,
    sidebar: provider.get(AppSidebarService).sidebar,
  };
}

describe("AppSidebar state contract", () => {
  test("initializes with expected defaults and persists open/width mutations", () => {
    const { backingStore, sidebar } = createTestSidebarService();

    expect(sidebar.open$.value).toBe(true);
    expect(sidebar.width$.value).toBe(248);
    expect(sidebar.resizing$.value).toBe(false);
    expect(sidebar.getCachedAppSidebarOpenState()).toBeUndefined();

    sidebar.toggleSidebar();
    expect(sidebar.open$.value).toBe(false);
    expect(sidebar.getCachedAppSidebarOpenState()).toBe(false);
    expect(backingStore.get<boolean>("app-sidebar-state:open")).toBe(false);

    sidebar.setOpen(true);
    expect(sidebar.open$.value).toBe(true);

    sidebar.setWidth(312);
    expect(sidebar.width$.value).toBe(312);
    expect(backingStore.get<number>("app-sidebar-state:width")).toBe(312);

    sidebar.setResizing(true);
    expect(sidebar.resizing$.value).toBe(true);
    sidebar.setResizing(false);
    expect(sidebar.resizing$.value).toBe(false);
  });
});
