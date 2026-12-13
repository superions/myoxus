import { I18n } from "@myoxus/i18n";
import { LiveData, OnEvent, Service } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import type { To } from "react-router";
import { Observable } from "rxjs";

import { ApplicationStarted } from "../../lifecycle";
import {
  AuthService,
  DefaultServerService,
  ServersService,
} from "../../server";
import type { DesktopApi } from "../entities/desktop-api";

/** Subscribe before requesting the snapshot. An event always supersedes a
 * pending read, including when a restored view mounts late. */
function windowFlag(
  listen: (publish: (value: boolean) => void) => () => void,
  read: () => Promise<boolean | undefined>,
) {
  return LiveData.from(
    new Observable<boolean>((subscriber) => {
      let observed = false;
      const unsubscribe = listen((value) => {
        observed = true;
        subscriber.next(value);
      });
      read()
        .then((value) => {
          if (!observed && value !== undefined) subscriber.next(value);
        })
        .catch(console.error);
      return unsubscribe;
    }),
    false,
  );
}

@OnEvent(ApplicationStarted, (e) => e.setupStartListener)
export class DesktopApiService extends Service {
  constructor(public readonly api: DesktopApi) {
    super();
    if (!api.handler || !api.events) {
      throw new Error("DesktopApi is not initialized");
    }
  }

  get appInfo() {
    return this.api.appInfo;
  }

  get handler() {
    return this.api.handler;
  }

  get events() {
    return this.api.events;
  }

  get sharedStorage() {
    return this.api.sharedStorage;
  }

  async showTab(tabId: string, to?: To) {
    if (to) {
      const url = new URL(to.toString());
      const tabs = await this.api.handler.ui.getTabViewsMeta();
      const tab = tabs.workbenches.find((t) => t.id === tabId);
      if (tab) {
        const basename = tab.basename;
        if (url.pathname.startsWith(basename)) {
          const pathname = url.pathname.slice(basename.length);
          await this.api.handler.ui.tabGoTo(
            tabId,
            pathname + url.search + url.hash,
          );
        }
      }
    }
    await this.api.handler.ui.showTab(tabId);
  }

  private setupStartListener() {
    this.setupCommonUIEvents();
    this.setupAuthRequestEvent();
  }

  readonly maximized$ = windowFlag(
    (publish) => this.events.ui.onMaximized(publish),
    () => this.handler.ui.isMaximized(),
  );
  readonly fullscreen$ = windowFlag(
    (publish) => this.events.ui.onFullScreen(publish),
    () => this.handler.ui.isFullScreen(),
  );
  readonly activeTab$ = windowFlag(
    (publish) =>
      this.events.ui.onActiveTabChanged((id) =>
        publish(id === this.appInfo.viewId),
      ),
    () => this.handler.ui.isActiveTab(),
  );

  private setupCommonUIEvents() {
    if (this.api.appInfo.windowName !== "main") {
      return;
    }

    const { dataset } = document.documentElement;
    const maximized = this.maximized$.subscribe((value) => {
      dataset.maximized = String(value);
    });
    const fullscreen = this.fullscreen$.subscribe((value) => {
      dataset.fullscreen = String(value);
    });
    this.disposables.push(
      () => maximized.unsubscribe(),
      () => fullscreen.unsubscribe(),
    );
    if (!this.appInfo.viewId) return;
    const active = this.activeTab$.subscribe((value) => {
      dataset.active = String(value);
    });
    this.disposables.push(() => active.unsubscribe());
    const dragStart = () => {
      dataset.dragging = "true";
    };
    const dragEnd = () => {
      dataset.dragging = "false";
    };
    window.addEventListener("dragstart", dragStart);
    window.addEventListener("dragend", dragEnd);
    this.disposables.push(() => {
      window.removeEventListener("dragstart", dragStart);
      window.removeEventListener("dragend", dragEnd);
    });
  }

  private setupAuthRequestEvent() {
    this.events.ui.onAuthenticationRequest(({ method, payload, server }) => {
      (async () => {
        if (!(await this.api.handler.ui.isActiveTab())) {
          return;
        }

        // Dynamically get these services to avoid circular dependencies
        const serversService = this.framework.get(ServersService);
        const defaultServerService = this.framework.get(DefaultServerService);

        let targetServer;
        if (server) {
          targetServer = await serversService.addOrGetServerByBaseUrl(server);
        } else {
          targetServer = defaultServerService.server$.value;
        }
        if (!targetServer) {
          throw new Error("No configured server for authentication");
        }
        const authService = targetServer.scope.get(AuthService);

        switch (method) {
          case "magic-link": {
            const { email, token } = payload;
            await authService.signInMagicLink(email, token);
            break;
          }
          case "oauth": {
            const { code, state, provider } = payload;
            await authService.signInOauth(code, state, provider);
            break;
          }
          case "open-app-signin": {
            const code = (payload as { code?: unknown }).code;
            if (typeof code !== "string" || !code) {
              throw new Error("Invalid open-app sign-in payload");
            }
            await authService.signInOpenAppSignInCode(code);
            break;
          }
        }
      })().catch((e) => {
        notify.error({
          title: I18n["com.myoxus.auth.toast.title.failed"](),
          message: (e as any).message,
        });
      });
    });
  }
}
