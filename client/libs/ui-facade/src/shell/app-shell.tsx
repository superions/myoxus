// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

/** Shared application viewport and main-region structure. */
import { Box } from "@mantine/core";
import { cssVar } from "@myoxus/theme";
import {
  createContext,
  forwardRef,
  type AnchorHTMLAttributes,
  type HTMLAttributes,
  type MouseEvent,
  type PropsWithChildren,
  useContext,
} from "react";

import { joinClassName } from "../helpers/class-name";

export const APP_MAIN_LANDMARK_ID = "myoxus-main-content";

const InsideMainLandmarkContext = createContext(false);

/** Returns `true` when rendered inside an enclosing `<AppMainRegion>` `<main>` landmark. */
export function useIsInsideMainLandmark(): boolean {
  return useContext(InsideMainLandmarkContext);
}

/**
 * Keyboard-reachable skip-to-content link visually revealed on `:focus` / `:focus-visible`.
 * Focuses the target semantic `<main>` landmark cleanly without scrolling the outer shell.
 */
export function AppSkipToContentLink({
  children,
  className,
  onClick,
  targetId = APP_MAIN_LANDMARK_ID,
  "data-myoxus-ui-role": uiRole = "app-skip-to-content",
  ...props
}: PropsWithChildren<
  Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "href"> & {
    targetId?: string;
    "data-myoxus-ui-role"?: string;
  }
>) {
  const handleClick = (event: MouseEvent<HTMLAnchorElement>) => {
    onClick?.(event);
    if (event.defaultPrevented || typeof document === "undefined") return;
    const target = document.getElementById(targetId);
    if (target) {
      event.preventDefault();
      target.focus({ preventScroll: true });
    }
  };

  return (
    <a
      {...props}
      className={joinClassName("myoxus-skip-to-content", className)}
      data-myoxus-ui-role={uiRole}
      href={`#${targetId}`}
      onClick={handleClick}
    >
      {children}
    </a>
  );
}

export function AppShellRoot({
  children,
  className,
  "data-myoxus-ui-role": uiRole = "app-shell-root",
  ...props
}: PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & { "data-myoxus-ui-role"?: string }
>) {
  return (
    <Box
      {...props}
      bg={cssVar("backgroundPrimaryColor")}
      className={className}
      data-myoxus-ui-role={uiRole}
      display="flex"
      flex="1 1 auto"
      h={"100dvh"}
      pos="relative"
      w="100%"
      style={{ overflow: "hidden", ...props.style }}
    >
      {children}
    </Box>
  );
}

type AppContainerRoleProps = PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & { "data-myoxus-ui-role"?: string }
>;

export function AppContainerRoot({
  children,
  className,
  noisyBackground = false,
  translucent = false,
  "data-myoxus-ui-role": uiRole = "app-container-root",
  ...props
}: AppContainerRoleProps & {
  noisyBackground?: boolean;
  translucent?: boolean;
}) {
  return (
    <AppShellRoot
      {...props}
      className={joinClassName("myoxus-app-container-root", className)}
      data-noise-background={noisyBackground ? "true" : "false"}
      data-translucent={translucent ? "true" : "false"}
      data-myoxus-ui-role={uiRole}
    >
      {children}
    </AppShellRoot>
  );
}

export function AppContainerLayout({
  children,
  variant,
  "data-myoxus-ui-role": uiRole = "app-container-layout",
  ...props
}: AppContainerRoleProps & { variant: "browser" | "desktop" }) {
  return (
    <Box
      {...props}
      data-variant={variant}
      data-myoxus-ui-role={uiRole}
      display="flex"
      h="100%"
      mih={0}
      miw={0}
      pos="relative"
      w="100%"
      style={{
        flexDirection: "column",
        overflow: "hidden",
        ...props.style,
      }}
    >
      {children}
    </Box>
  );
}

/**
 * Full-width non-shrinking top slot inside `AppContainerLayout` for shell-wide
 * status banners (such as Desktop compatibility notices or Browser Web
 * connectivity banners). Participates in normal vertical flex flow so the
 * sidebar+main body below never clips or renders sideways.
 */
export function AppContainerBannerSlot({
  children,
  "data-myoxus-ui-role": uiRole = "app-container-banner-slot",
  ...props
}: AppContainerRoleProps) {
  return (
    <Box
      {...props}
      data-myoxus-ui-role={uiRole}
      flex="0 0 auto"
      miw={0}
      pos="relative"
      w="100%"
      style={{
        zIndex: 1,
        ...props.style,
      }}
    >
      {children}
    </Box>
  );
}

/**
 * Horizontal sidebar + main content row inside `AppContainerLayout`.
 * Uses `flex="1 1 auto"` and `mih={0}` so top bars and shell banners above it
 * never require fragile `calc(100% - ...)` height math or clip bottom chrome.
 */
export function AppContainerBody({
  children,
  "data-myoxus-ui-role": uiRole = "app-container-body",
  ...props
}: AppContainerRoleProps) {
  return (
    <Box
      {...props}
      data-myoxus-ui-role={uiRole}
      display="flex"
      flex="1 1 auto"
      mih={0}
      miw={0}
      pos="relative"
      w="100%"
      style={{
        flexDirection: "row",
        overflow: "hidden",
        ...props.style,
      }}
    >
      {children}
    </Box>
  );
}

export function AppContainerDesktopTabsHeader({
  children,
  "data-myoxus-ui-role": uiRole = "app-container-desktop-tabs-header",
  ...props
}: AppContainerRoleProps) {
  return (
    <Box
      {...props}
      data-myoxus-ui-role={uiRole}
      display="flex"
      flex="0 0 auto"
      h="var(--myoxus-app-tab-strip-height)"
      w="100%"
      style={{
        flexDirection: "row",
        overflow: "hidden",
        zIndex: 1,
        ...props.style,
      }}
    >
      {children}
    </Box>
  );
}

export function AppContainerDesktopMain({
  children,
  "data-myoxus-ui-role": uiRole = "app-container-desktop-main",
  ...props
}: AppContainerRoleProps) {
  return (
    <AppContainerBody {...props} data-myoxus-ui-role={uiRole}>
      {children}
    </AppContainerBody>
  );
}

export const AppMainRegion = forwardRef<
  HTMLElement,
  PropsWithChildren<
    HTMLAttributes<HTMLElement> & { "data-myoxus-ui-role"?: string }
  > & {
    clientBorder?: boolean;
    direction?: "row" | "column";
    isDesktop?: boolean;
    sideBarOpen?: boolean;
    transparent?: boolean;
  }
>(function AppMainRegion(
  {
    children,
    className,
    clientBorder = false,
    direction,
    id = APP_MAIN_LANDMARK_ID,
    isDesktop = false,
    sideBarOpen = false,
    tabIndex = -1,
    transparent = false,
    "data-myoxus-ui-role": uiRole = "app-main",
    ...props
  },
  ref,
) {
  return (
    <Box
      {...props}
      component="main"
      id={id}
      ref={ref}
      tabIndex={tabIndex}
      bg={transparent ? "transparent" : undefined}
      className={className}
      data-client-border={!isDesktop && clientBorder ? "true" : "false"}
      data-is-desktop={isDesktop ? "true" : "false"}
      data-side-bar-open={sideBarOpen ? "true" : "false"}
      data-transparent={transparent ? "true" : "false"}
      data-myoxus-ui-role={uiRole}
      display="flex"
      flex="1 1 auto"
      h="100%"
      maw="100%"
      mih={0}
      miw={0}
      p={!isDesktop && clientBorder ? "var(--mantine-spacing-sm)" : undefined}
      pl={!isDesktop && clientBorder && sideBarOpen ? 0 : undefined}
      pos="relative"
      w="100%"
      style={{
        borderRadius:
          !isDesktop && clientBorder ? "var(--mantine-radius-md)" : undefined,
        ...(direction ? { flexDirection: direction } : undefined),
        // AppMainRegion is a viewport boundary, not a scroll owner. Using clip
        // prevents browser focus/hover scrolling from moving the entire app;
        // nested Mantine page and widget containers own actual scrolling.
        overflow: "clip",
        outline: "none",
        zIndex: 0,
        ...props.style,
      }}
    >
      <InsideMainLandmarkContext.Provider value={true}>
        {children}
      </InsideMainLandmarkContext.Provider>
    </Box>
  );
});
