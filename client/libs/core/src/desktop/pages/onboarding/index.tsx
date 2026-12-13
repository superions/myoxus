import { DesktopApiService } from "@myoxus/core/modules/desktop-api";
import { useServiceOptional } from "@myoxus/infra";
import { useEffect } from "react";
import { redirect } from "react-router";

import { appConfigStorage } from "../../../components/hooks/use-app-config-storage";
import { Onboarding } from "../../../components/myoxus/onboarding/onboarding";

export function loader() {
  if (!BUILD_CONFIG.isElectron && !appConfigStorage.get("onBoarding")) {
    return redirect("/");
  }
  return null;
}

export function Component() {
  const desktopApi = useServiceOptional(DesktopApiService);
  useEffect(() => {
    desktopApi?.handler.ui.pingAppLayoutReady().catch(console.error);
  }, [desktopApi]);
  return (
    <Onboarding
      onOpenApp={
        desktopApi ? () => desktopApi.handler.ui.handleOpenMainApp() : undefined
      }
    />
  );
}
