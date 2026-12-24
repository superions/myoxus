import "@sentry/electron/preload";

import { contextBridge, webFrame } from "electron";

import { apis, appInfo, events } from "./electron-api";
import { mutateServerRegistry, sharedStorage } from "./shared-storage";
import { listenWorkerApis } from "./worker";

contextBridge.exposeInMainWorld("__appInfo", appInfo);
contextBridge.exposeInMainWorld("__apis", {
  ...apis,
  sharedStorage: { ...apis.sharedStorage, mutateServerRegistry },
});
contextBridge.exposeInMainWorld("__events", events);
contextBridge.exposeInMainWorld("__sharedStorage", sharedStorage);

listenWorkerApis();

// Preloads run in the isolated renderer world. Keep DOM types out of Main.
declare const window: EventTarget;
declare const document: EventTarget & {
  documentElement: {
    style: { setProperty(name: string, value: string): void };
  } | null;
};

if (process.platform === "darwin" && appInfo.windowName === "main") {
  // Native traffic lights stay the same size in DIP when page zoom changes.
  let previousZoom = 0;
  const syncTrafficLights = () => {
    const zoom = webFrame.getZoomFactor();
    if (zoom === previousZoom || !document.documentElement) return;
    previousZoom = zoom;
    document.documentElement.style.setProperty(
      "--myoxus-traffic-light-reserve",
      Math.ceil((Math.round(14 * zoom) + 56) / zoom) + "px",
    );
    apis.ui.handleWindowResize().catch(console.error);
  };
  window.addEventListener("DOMContentLoaded", syncTrafficLights, {
    once: true,
  });
  window.addEventListener("resize", syncTrafficLights);
  // Hidden tabs and the loading shell share per-origin zoom and must reconcile
  // their reserve immediately when revealed or unhidden.
  document.addEventListener("visibilitychange", syncTrafficLights);
  window.addEventListener("focus", syncTrafficLights);
}
