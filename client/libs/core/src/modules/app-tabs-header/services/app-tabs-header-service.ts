import { LiveData, Service } from "@myoxus/infra";
import { Observable } from "rxjs";

import type { ClientEvents, DesktopApiService } from "../../desktop-api";

export type TabStatus = Parameters<
  Parameters<NonNullable<ClientEvents>["ui"]["onTabsStatusChange"]>[0]
>[0][number];

export class AppTabsHeaderService extends Service {
  constructor(private readonly desktopApi: DesktopApiService) {
    super();
  }

  tabsStatus$ = LiveData.from<TabStatus[]>(
    new Observable((subscriber) => {
      let observed = false;
      const unsubscribe = this.desktopApi.events.ui.onTabsStatusChange(
        (tabs) => {
          observed = true;
          subscriber.next(tabs);
        },
      );
      this.desktopApi.handler.ui
        .getTabsStatus()
        .then((tabs) => {
          if (!observed) subscriber.next(tabs);
        })
        .catch(console.error);
      return unsubscribe;
    }),
    [],
  );

  showContextMenu = this.desktopApi.handler.ui.showTabContextMenu;

  activateView = this.desktopApi.handler.ui.activateView;

  closeTab = this.desktopApi.handler.ui.closeTab;

  onAddTab = this.desktopApi.handler.ui.addTab;

  onAddDocTab = async (
    docId: string,
    targetTabId?: string,
    edge?: "left" | "right",
  ) => {
    await this.desktopApi.handler.ui.addTab({
      view: {
        path: {
          pathname: "/" + docId,
        },
      },
      target: targetTabId,
      edge,
    });
  };

  onAddTagTab = async (
    tagId: string,
    targetTabId?: string,
    edge?: "left" | "right",
  ) => {
    await this.desktopApi.handler.ui.addTab({
      view: {
        path: {
          pathname: "/tag/" + tagId,
        },
      },
      target: targetTabId,
      edge,
    });
  };

  onAddCollectionTab = async (
    collectionId: string,
    targetTabId?: string,
    edge?: "left" | "right",
  ) => {
    const search = new URLSearchParams({ collection: collectionId });
    await this.desktopApi.handler.ui.addTab({
      view: {
        path: {
          pathname: "/all",
          search: `?${search.toString()}`,
        },
      },
      target: targetTabId,
      edge,
    });
  };

  onToggleRightSidebar = this.desktopApi.handler.ui.toggleRightSidebar;

  moveTab = this.desktopApi.handler.ui.moveTab;
}
