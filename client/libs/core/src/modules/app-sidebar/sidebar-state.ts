// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  createIdentifier,
  Entity,
  LiveData,
  type Memento,
  Service,
  wrapMemento,
} from "@myoxus/infra";
import { map } from "rxjs";

import type { GlobalState } from "../storage";

const DEFAULT_SIDEBAR_OPEN = true;
const DEFAULT_SIDEBAR_WIDTH = 248;
const STORAGE_NAMESPACE = "app-sidebar-state:";

const SIDEBAR_FIELD = {
  open: "open",
  width: "width",
} as const;

export const AppSidebarState = createIdentifier<Memento>("AppSidebarState");
export type AppSidebarState = Memento;

/** Namespaced global-state adapter persisting sidebar open and width preferences. */
export class AppSidebarStateStorage implements Memento {
  private readonly store: Memento;

  constructor(globalState: GlobalState) {
    this.store = wrapMemento(globalState, STORAGE_NAMESPACE);
  }

  keys(): string[] {
    return this.store.keys();
  }

  get<T>(key: string): T | undefined {
    return this.store.get<T>(key);
  }

  watch<T>(key: string) {
    return this.store.watch<T>(key);
  }

  set<T>(key: string, value: T): void {
    this.store.set<T>(key, value);
  }

  del(key: string): void {
    this.store.del(key);
  }

  clear(): void {
    this.store.clear();
  }
}

/** Reactive navigation sidebar geometry and visibility state entity. */
export class AppSidebar extends Entity {
  readonly open$: LiveData<boolean>;
  readonly width$: LiveData<number>;
  readonly resizing$ = new LiveData<boolean>(false);

  constructor(private readonly persisted: AppSidebarState) {
    super();

    this.open$ = LiveData.from(
      this.persisted
        .watch<boolean>(SIDEBAR_FIELD.open)
        .pipe(map((stored) => stored ?? DEFAULT_SIDEBAR_OPEN)),
      this.persisted.get<boolean>(SIDEBAR_FIELD.open) ?? DEFAULT_SIDEBAR_OPEN,
    );

    this.width$ = LiveData.from(
      this.persisted
        .watch<number>(SIDEBAR_FIELD.width)
        .pipe(map((stored) => stored ?? DEFAULT_SIDEBAR_WIDTH)),
      this.persisted.get<number>(SIDEBAR_FIELD.width) ?? DEFAULT_SIDEBAR_WIDTH,
    );
  }

  getCachedAppSidebarOpenState = (): boolean | undefined => {
    return this.persisted.get<boolean>(SIDEBAR_FIELD.open);
  };

  setOpen = (nextOpen: boolean): void => {
    this.persisted.set(SIDEBAR_FIELD.open, nextOpen);
  };

  toggleSidebar = (): void => {
    this.setOpen(!this.open$.value);
  };

  setResizing = (active: boolean): void => {
    this.resizing$.next(active);
  };

  setWidth = (pixels: number): void => {
    this.persisted.set(SIDEBAR_FIELD.width, pixels);
  };
}

/** Application-scoped owner exposing the singleton AppSidebar entity. */
export class AppSidebarService extends Service {
  readonly sidebar = this.framework.createEntity(AppSidebar);
}
