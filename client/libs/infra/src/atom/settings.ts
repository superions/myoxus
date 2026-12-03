/**
 * @file settings.ts — @myoxus/infra (device settings)
 *
 * `LiveData`-backed persisted device settings stored under
 * `myoxus-device-settings` in `localStorage`. On Electron, changes to
 * auto-update settings are synced to the native updater API.
 *
 * Account preferences deliberately do not belong here. They are persisted by
 * the server and cached by `UserPreferencesService`.
 */

import { DebugLogger } from "@myoxus/debug";
import { getDesktopBridge } from "@myoxus/desktop-api-contract/bridge";
import { setupGlobal } from "@myoxus/env/global";

import { LiveData } from "../livedata";

setupGlobal();

const logger = new DebugLogger("myoxus:settings");

/**
 * The shape of all persisted device settings.
 *
 * Defaults are applied at initialisation time and may vary by platform
 * (e.g. `clientBorder` defaults to `true` on Electron/macOS).
 */
export type DeviceSetting = {
  /**
   * Whether to render a custom client-side window border.
   * Defaults to `true` on Electron (non-Windows) where the native title bar
   * is hidden.
   */
  clientBorder: boolean;
  /**
   * The style of the window frame.
   * `'frameless'` hides the native title bar; `'NativeTitleBar'` shows it.
   */
  windowFrameStyle: "frameless" | "NativeTitleBar";
  /** Whether to enable a blurred background effect (macOS Electron only). */
  enableBlurBackground: boolean;
  /** Whether the Electron app checks for updates automatically on launch. */
  autoCheckUpdate: boolean;
  /** Whether the Electron app downloads updates automatically after checking. */
  autoDownloadUpdate: boolean;
};

/** All valid values for the `windowFrameStyle` setting. */
export const windowFrameStyleOptions: DeviceSetting["windowFrameStyle"][] = [
  "frameless",
  "NativeTitleBar",
];

export const DEVICE_SETTINGS_STORAGE_KEY = "myoxus-device-settings";

function getDefaultDeviceSettings(): DeviceSetting {
  return {
    clientBorder: BUILD_CONFIG.isElectron && !environment.isWindows,
    windowFrameStyle: "frameless",
    enableBlurBackground: BUILD_CONFIG.isElectron && environment.isMacOs,
    autoCheckUpdate: true,
    autoDownloadUpdate: true,
  };
}

function readStoredDeviceSettings(): DeviceSetting {
  const defaults = getDefaultDeviceSettings();
  try {
    if (typeof localStorage === "undefined") {
      return defaults;
    }
    const raw = localStorage.getItem(DEVICE_SETTINGS_STORAGE_KEY);
    if (!raw) {
      return defaults;
    }
    const parsed = JSON.parse(raw) as Partial<DeviceSetting> | null;
    if (!parsed || typeof parsed !== "object") {
      return defaults;
    }
    return { ...defaults, ...parsed };
  } catch (error) {
    logger.warn("failed to read stored device settings, using defaults", error);
    return defaults;
  }
}

function writeStoredDeviceSettings(settings: DeviceSetting): void {
  try {
    if (typeof localStorage === "undefined") {
      return;
    }
    localStorage.setItem(DEVICE_SETTINGS_STORAGE_KEY, JSON.stringify(settings));
  } catch (error) {
    logger.warn("failed to persist device settings", error);
  }
}

function syncDeviceSettingsToElectron(settings: DeviceSetting): void {
  if (!BUILD_CONFIG.isElectron) {
    return;
  }
  logger.debug("sync settings to electron", settings);
  // `getDesktopBridge()` throws on partial globals (test harnesses, partial
  // preload scripts). Tolerate that here so a stale or dev-only bridge
  // surface does not crash when settings are read outside Electron renderer.
  let bridge: ReturnType<typeof getDesktopBridge> = null;
  try {
    bridge = getDesktopBridge();
  } catch (error) {
    logger.warn("desktop bridge unavailable, skipping updater sync", error);
  }
  bridge?.apis?.updater
    ?.setConfig?.({
      autoCheckUpdate: settings.autoCheckUpdate,
      autoDownloadUpdate: settings.autoDownloadUpdate,
    })
    ?.catch((err: Error) => {
      console.error(err);
    });
}

let electronSyncedInitially = false;

function ensureInitialElectronSync(settings: DeviceSetting): void {
  if (electronSyncedInitially || !BUILD_CONFIG.isElectron) {
    return;
  }
  electronSyncedInitially = true;
  syncDeviceSettingsToElectron(settings);
}

/** Reactive `LiveData` store for persisted device settings. */
export const deviceSetting$ = new LiveData<DeviceSetting>(
  readStoredDeviceSettings(),
);

if (typeof window !== "undefined") {
  window.addEventListener("storage", (event) => {
    if (event.key !== null && event.key !== DEVICE_SETTINGS_STORAGE_KEY) {
      return;
    }
    deviceSetting$.next(readStoredDeviceSettings());
  });
}

/** Reads the current persisted device settings (triggering one-time Electron sync). */
export function getDeviceSettings(): DeviceSetting {
  const current = deviceSetting$.value;
  ensureInitialElectronSync(current);
  return current;
}

export type DeviceSettingUpdate =
  Partial<DeviceSetting> | ((prev: DeviceSetting) => Partial<DeviceSetting>);

/** Merges a partial update into persisted device settings and syncs Electron updater config. */
export function updateDeviceSettings(apply: DeviceSettingUpdate): void {
  const prev = deviceSetting$.value;
  const patch = typeof apply === "function" ? apply(prev) : apply;
  const next: DeviceSetting = { ...prev, ...patch };
  writeStoredDeviceSettings(next);
  deviceSetting$.next(next);
  electronSyncedInitially = true;
  syncDeviceSettingsToElectron(next);
}
