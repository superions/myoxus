import { UrlService } from "@myoxus/core/modules/url";
import type { UpdaterState } from "@myoxus/desktop-api-contract";
import { getDesktopBridge } from "@myoxus/desktop-api-contract/bridge";
import { useI18n } from "@myoxus/i18n";
import {
  deviceSetting$,
  getDeviceSettings,
  LiveData,
  updateDeviceSettings,
  useLiveData,
  useService,
} from "@myoxus/infra";
import { track } from "@myoxus/track";
import { notify } from "@myoxus/ui-facade";
import { useCallback, useEffect, useState } from "react";
import { Observable } from "rxjs";

import { useAsyncCallback } from "./myoxus-async-hooks";

const CHANGELOG_CHECKED_STORAGE_KEY = "myoxus:client-changelog-checked";

function readChangelogChecked(): Record<string, boolean> {
  try {
    if (typeof localStorage === "undefined") {
      return {};
    }
    const raw = localStorage.getItem(CHANGELOG_CHECKED_STORAGE_KEY);
    if (!raw) {
      return {};
    }
    const parsed = JSON.parse(raw) as Record<string, boolean> | null;
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

function writeChangelogChecked(mapping: Record<string, boolean>): void {
  try {
    if (typeof localStorage === "undefined") {
      return;
    }
    localStorage.setItem(
      CHANGELOG_CHECKED_STORAGE_KEY,
      JSON.stringify(mapping),
    );
  } catch {
    // Ignore storage write failures (private browsing / quota).
  }
}

const desktopBridge = getDesktopBridge();
const apis = desktopBridge?.apis;
const events = desktopBridge?.events;

const updaterState$ = LiveData.from<UpdaterState | null>(
  new Observable<UpdaterState | null>((subscriber) => {
    subscriber.next(null);
    if (!BUILD_CONFIG.isElectron || !events || !apis) {
      subscriber.complete();
      return;
    }
    let observed = false;
    let disposed = false;
    const unsubscribe = events.updater.onStateChange((state) => {
      observed = true;
      subscriber.next(state);
    });
    // Subscribe before the snapshot; an older reply must not overwrite an event.
    void apis.updater
      .getState()
      .then((state) => {
        if (!disposed && !observed) subscriber.next(state);
      })
      .catch((error) => {
        if (!disposed) subscriber.error(error);
      });
    return () => {
      disposed = true;
      unsubscribe();
    };
  }),
  null,
);

export const updateReady$ = updaterState$.map((state) => state?.ready ?? null);
export const updateAvailable$ = updaterState$.map(
  (state) => state?.available ?? null,
);
export const downloadProgress$ = updaterState$.map(
  (state) => state?.progress ?? null,
);

export const changelogChecked$ = new LiveData<Record<string, boolean>>(
  readChangelogChecked(),
);

export const checkingForUpdates$ = new LiveData(false);

export const useAppUpdater = () => {
  const t = useI18n();
  const updaterState = useLiveData(updaterState$);
  const nativeUpdatesEnabled = updaterState?.availability.state === "enabled";
  const externalMacosInstall =
    updaterState?.availability.state === "disabled" &&
    updaterState.availability.reason === "external-macos-install";
  const [appQuitting, setAppQuitting] = useState(false);
  const updateReady = useLiveData(updateReady$);
  const updateAvailable = useLiveData(updateAvailable$);
  const urlService = useService(UrlService);
  const setting = useLiveData(deviceSetting$);
  const downloadProgress = useLiveData(downloadProgress$);
  const changelogChecked = useLiveData(changelogChecked$);
  const checkingForUpdates = useLiveData(checkingForUpdates$);
  const [currentVersion, setCurrentVersion] = useState<string | undefined>(
    undefined,
  );

  useEffect(() => {
    getDeviceSettings();
  }, []);

  useEffect(() => {
    let active = true;
    void apis?.updater
      .currentVersion()
      .then((version) => {
        if (active) {
          setCurrentVersion(version);
        }
      })
      .catch(() => {
        // Ignore version lookup failures outside Electron main IPC.
      });
    return () => {
      active = false;
    };
  }, []);

  const changelogUnread = currentVersion
    ? !changelogChecked[currentVersion]
    : false;

  const setChangelogChecked = useCallback(
    async (checked: boolean) => {
      const version =
        currentVersion ??
        (await apis?.updater.currentVersion().catch(() => undefined));
      if (!version) {
        return;
      }
      const next = {
        ...readChangelogChecked(),
        ...changelogChecked$.value,
        [version]: checked,
      };
      writeChangelogChecked(next);
      changelogChecked$.next(next);
    },
    [currentVersion],
  );

  const quitAndInstall = useCallback(() => {
    track.$.navigationPanel.bottomButtons.quitAndInstall();
    if (nativeUpdatesEnabled && updateReady && !appQuitting && apis) {
      setAppQuitting(true);
      void apis.updater
        .quitAndInstall()
        .catch((err) => {
          console.error(err);
          notify.error({ title: t["com.myoxus.common.operation-failed"]() });
        })
        .finally(() => {
          // Admission can be canceled and installers can fail without an exit.
          // Keep restart/retry usable when Main returns control to this window.
          setAppQuitting(false);
        });
    }
  }, [appQuitting, nativeUpdatesEnabled, t, updateReady]);

  const checkForUpdates = useCallback(async () => {
    track.$.settingsPanel.about.checkUpdates();
    if (!nativeUpdatesEnabled || checkingForUpdates$.value) {
      return;
    }
    checkingForUpdates$.next(true);
    try {
      const updateInfo = await apis?.updater.checkForUpdates();
      if (!updateInfo || updateInfo.state === "unavailable") return null;
      return updateInfo.version ?? false;
    } catch (err) {
      console.error("Error checking for updates:", err);
      return null;
    } finally {
      checkingForUpdates$.next(false);
    }
  }, [nativeUpdatesEnabled]);

  const downloadUpdate = useCallback(() => {
    if (!nativeUpdatesEnabled) return;
    track.$.settingsPanel.about.downloadUpdate();
    apis?.updater.downloadUpdate().catch((err) => {
      console.error("Error downloading update:", err);
    });
  }, [nativeUpdatesEnabled]);

  const openDownloadPage = useCallback(() => {
    urlService.openExternal(BUILD_CONFIG.downloadUrl);
  }, [urlService]);

  const toggleAutoDownload = useCallback((enable: boolean) => {
    track.$.settingsPanel.about.changeAppSetting({
      key: "autoDownload",
      value: enable,
    });
    updateDeviceSettings({
      autoDownloadUpdate: enable,
    });
  }, []);

  const toggleAutoCheck = useCallback((enable: boolean) => {
    track.$.settingsPanel.about.changeAppSetting({
      key: "autoCheckUpdates",
      value: enable,
    });
    updateDeviceSettings({
      autoCheckUpdate: enable,
    });
  }, []);

  const openChangelog = useAsyncCallback(async () => {
    track.$.navigationPanel.bottomButtons.openChangelog();
    urlService.openPopupWindow(BUILD_CONFIG.changelogUrl);
    await setChangelogChecked(true);
  }, [setChangelogChecked, urlService]);

  const dismissChangelog = useAsyncCallback(async () => {
    track.$.navigationPanel.bottomButtons.dismissChangelog();
    await setChangelogChecked(true);
  }, [setChangelogChecked]);

  return {
    updaterState,
    nativeUpdatesEnabled,
    externalMacosInstall,
    openDownloadPage,
    quitAndInstall,
    checkForUpdates,
    downloadUpdate,
    toggleAutoDownload,
    toggleAutoCheck,
    appQuitting,
    checkingForUpdates,
    autoCheck: setting.autoCheckUpdate,
    autoDownload: setting.autoDownloadUpdate,
    changelogUnread,
    openChangelog,
    dismissChangelog,
    updateReady,
    updateAvailable,
    downloadProgress,
    currentVersion,
  };
};
