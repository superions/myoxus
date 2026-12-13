import { DesktopApiService } from "@myoxus/core/modules/desktop-api";
import { I18nService } from "@myoxus/core/modules/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import { useEffect } from "react";

export const DesktopLanguageSync = () => {
  const i18nService = useService(I18nService);
  const currentLanguage = useLiveData(i18nService.i18n.currentLanguageKey$);
  const desktop = useService(DesktopApiService);
  const active = useLiveData(desktop.activeTab$);

  useEffect(() => {
    if (!active || !currentLanguage) return;
    desktop.handler.i18n.changeLanguage(currentLanguage).catch((err) => {
      console.error(err);
    });
  }, [active, currentLanguage, desktop]);

  return null;
};
