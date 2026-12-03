// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type DeviceSetting,
  deviceSetting$,
  getDeviceSettings,
  updateDeviceSettings,
  useLiveData,
} from "@myoxus/infra";
import { useCallback, useEffect, useMemo } from "react";

export function useDeviceSettingHelper() {
  const deviceSettings = useLiveData(deviceSetting$);

  useEffect(() => {
    getDeviceSettings();
  }, []);

  const updateSettings = useCallback(
    <K extends keyof DeviceSetting>(key: K, value: DeviceSetting[K]) => {
      updateDeviceSettings({ [key]: value });
    },
    [],
  );

  return useMemo(
    () => ({ deviceSettings, updateSettings }),
    [deviceSettings, updateSettings],
  );
}
