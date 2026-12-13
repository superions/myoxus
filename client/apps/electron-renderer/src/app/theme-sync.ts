import { DesktopApiService } from "@myoxus/core/modules/desktop-api";
import { useLiveData, useService } from "@myoxus/infra";
import { useMyoxusTheme } from "@myoxus/ui-facade/provider";
import { useLayoutEffect } from "react";

export const DesktopThemeSync = () => {
  const { theme } = useMyoxusTheme();
  const desktop = useService(DesktopApiService);
  const active = useLiveData(desktop.activeTab$);
  useLayoutEffect(() => {
    // Preserve "system" so a change of OS appearance can still reach matchMedia.
    if (active)
      desktop.handler.ui.handleThemeChange(theme).catch(console.error);
  }, [active, desktop, theme]);
  return null;
};
