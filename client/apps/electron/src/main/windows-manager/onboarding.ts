import { join } from "node:path";

import { BrowserWindow, screen } from "electron";

import { isDev } from "../config";
import { onboardingViewUrl } from "../constants";
import { logger } from "../logger";
import { getRendererAdditionalArguments } from "../renderer-arguments";
import { buildWebPreferences } from "../web-preferences";
import { fullscreenAndCenter, getScreenSize } from "./utils";

const pendingLayouts = new WeakMap<Electron.WebContents, () => void>();

export function markOnboardingReady(sender: Electron.WebContents) {
  const ready = pendingLayouts.get(sender);
  if (!ready) return false;
  ready();
  return true;
}

async function createOnboardingWindow(additionalArguments: string[]) {
  logger.info("creating onboarding window");

  // get user's screen size
  const { width, height } = getScreenSize(screen.getPrimaryDisplay());

  const browserWindow = new BrowserWindow({
    width,
    height,
    frame: false,
    show: false,
    resizable: false,
    closable: false,
    minimizable: false,
    movable: false,
    titleBarStyle: "hidden",
    maximizable: false,
    fullscreenable: false,
    // skipTaskbar: true,
    transparent: true,
    hasShadow: false,
    roundedCorners: false,
    webPreferences: buildWebPreferences({
      webgl: true,
      preload: join(__dirname, "./preload.js"),
      additionalArguments: additionalArguments,
    }),
  });

  // workaround for the phantom title bar on windows when losing focus
  // see https://github.com/electron/electron/issues/39959#issuecomment-1758736966
  browserWindow.on("focus", () => {
    browserWindow.setBackgroundColor("#00000000");
  });

  browserWindow.on("blur", () => {
    browserWindow.setBackgroundColor("#00000000");
  });

  const layout = Promise.withResolvers<void>();
  pendingLayouts.set(browserWindow.webContents, layout.resolve);
  browserWindow.once("closed", () => layout.resolve());
  browserWindow.webContents.setZoomFactor(1);
  fullscreenAndCenter(browserWindow);

  // When moved to another screen, resize to fit the screen
  browserWindow.on("moved", () => {
    fullscreenAndCenter(browserWindow);
  });

  if (isDev) {
    browserWindow.webContents.openDevTools();
  }

  await browserWindow.loadURL(onboardingViewUrl);
  // The launcher alone shows the window, after React mounted its controls.
  const deadline = setTimeout(
    () => layout.reject(new Error("Onboarding layout unavailable")),
    30000,
  );
  try {
    await layout.promise;
  } finally {
    clearTimeout(deadline);
  }

  return browserWindow;
}

let onBoardingWindow: Promise<BrowserWindow> | undefined;

export async function getOrCreateOnboardingWindow() {
  const additionalArguments =
    await getRendererAdditionalArguments("onboarding");
  if (
    !onBoardingWindow ||
    (await onBoardingWindow.then((w) => w.isDestroyed()))
  ) {
    onBoardingWindow = createOnboardingWindow(additionalArguments);
  }

  return onBoardingWindow;
}

export async function getOnboardingWindow() {
  if (!onBoardingWindow) return;
  const window = await onBoardingWindow;
  if (window.isDestroyed()) return;
  return window;
}
