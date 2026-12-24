// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  AppContainerBody,
  AppContainerLayout,
  AppContainerRoot,
  AppMainRegion,
  Box,
  ResponsiveSidePanel,
  ShellBrandWordmark,
  SidebarHeaderControls,
  SidebarHeaderMainSlot,
  Stack,
} from "@myoxus/ui-facade";

/**
 * Lightweight hydration fallback shell for the top-level desktop/browser router.
 *
 * Intentionally avoids importing full `AppContainer`, `RootAppSidebar`, or
 * workspace feature services so Tier-0 startup bundles stay free of workspace
 * navigation, structure-tree, and SWR dependencies.
 */
export function AppContainerFallback() {
  return (
    <AppContainerRoot noisyBackground={false} translucent={false}>
      <AppContainerLayout
        variant={BUILD_CONFIG.isElectron ? "desktop" : "browser"}
      >
        <AppContainerBody>
          <ResponsiveSidePanel
            data-myoxus-ui-role="app-sidebar-shell"
            drawerOnNarrow={
              !BUILD_CONFIG.isElectron && !BUILD_CONFIG.isMobileEdition
            }
            onOpenChange={() => {}}
            opened
            side="left"
            surface="navigation"
          >
            <Stack
              component="nav"
              data-myoxus-ui-role="app-sidebar-nav"
              flex="1 1 auto"
              gap={0}
              h="100%"
              mih={0}
              miw={0}
              w="100%"
            >
              {!BUILD_CONFIG.isElectron ? (
                <SidebarHeaderControls data-myoxus-ui-role="app-sidebar-fallback-header">
                  <SidebarHeaderMainSlot>
                    <ShellBrandWordmark
                      alt="Myoxus"
                      data-myoxus-ui-role="app-sidebar-brand-logo"
                    />
                  </SidebarHeaderMainSlot>
                </SidebarHeaderControls>
              ) : null}
              <Box
                aria-busy="true"
                data-myoxus-ui-role="app-sidebar-fallback-body"
                flex="1 1 auto"
                mih={0}
              />
            </Stack>
          </ResponsiveSidePanel>
          <AppMainRegion
            clientBorder={false}
            data-myoxus-ui-role="app-main"
            data-testid="main-container"
            isDesktop={BUILD_CONFIG.isElectron}
            sideBarOpen={false}
            transparent={false}
          />
        </AppContainerBody>
      </AppContainerLayout>
    </AppContainerRoot>
  );
}
