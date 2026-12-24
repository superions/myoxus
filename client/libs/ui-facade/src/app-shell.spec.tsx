// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  AppContainerBannerSlot,
  AppContainerBody,
  AppContainerDesktopMain,
  AppContainerDesktopTabsHeader,
  AppContainerLayout,
  AppContainerRoot,
  AppMainRegion,
  AppSkipToContentLink,
  createSpotlight,
  Drawer,
  NoPermissionOrNotFound,
  NotFoundPage,
  SignInPageContainer,
  SpotlightAction,
  SpotlightActionsList,
  SpotlightRoot,
  Splitter,
} from "./index";
import { MyoxusUIProvider } from "./provider";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("app shell facade primitives", () => {
  test("render application shell roles and state attributes", () => {
    render(
      <MyoxusUIProvider>
        <AppContainerRoot noisyBackground translucent>
          <AppContainerLayout variant="desktop">
            <AppContainerDesktopTabsHeader>Tabs</AppContainerDesktopTabsHeader>
            <AppContainerDesktopMain>
              <AppMainRegion
                clientBorder
                isDesktop
                sideBarOpen
                data-testid="main"
              >
                Main
              </AppMainRegion>
            </AppContainerDesktopMain>
          </AppContainerLayout>
        </AppContainerRoot>
      </MyoxusUIProvider>,
    );

    const tabsHeader = screen
      .getByText("Tabs")
      .closest("[data-myoxus-ui-role]");
    expect(tabsHeader?.getAttribute("data-myoxus-ui-role")).toBe(
      "app-container-desktop-tabs-header",
    );

    const root = tabsHeader?.closest(
      '[data-myoxus-ui-role="app-container-root"]',
    );
    expect(root).not.toBeNull();
    expect(root?.getAttribute("data-noise-background")).toBe("true");
    expect(root?.getAttribute("data-translucent")).toBe("true");

    const layout = tabsHeader?.closest(
      '[data-myoxus-ui-role="app-container-layout"]',
    );
    expect(layout?.getAttribute("data-variant")).toBe("desktop");

    const desktopMain = screen
      .getByText("Main")
      .closest('[data-myoxus-ui-role="app-container-desktop-main"]');
    expect(desktopMain).not.toBeNull();
    expect((layout as HTMLElement).style.flexDirection).toBe("column");
    expect((desktopMain as HTMLElement).style.flexDirection).toBe("row");
    expect((desktopMain as HTMLElement).style.height).not.toContain("calc(");

    const main = screen.getByTestId("main");
    expect(main.tagName).toBe("MAIN");
    expect(main.getAttribute("tabindex")).toBe("-1");
    expect(main.getAttribute("data-myoxus-ui-role")).toBe("app-main");
    expect(main.getAttribute("data-client-border")).toBe("false");
    expect(main.getAttribute("data-is-desktop")).toBe("true");
    expect(main.getAttribute("data-side-bar-open")).toBe("true");
    expect(main.style.overflow).toBe("clip");
  });

  test("stacks shell banner slot above a clip-free flex row body in desktop and browser layouts", () => {
    render(
      <MyoxusUIProvider>
        <AppContainerRoot>
          <AppContainerLayout variant="desktop" data-testid="desktop-layout">
            <AppContainerDesktopTabsHeader data-testid="tabs-header">
              Tabs
            </AppContainerDesktopTabsHeader>
            <AppContainerBannerSlot data-testid="desktop-banner">
              Compatibility notice
            </AppContainerBannerSlot>
            <AppContainerDesktopMain data-testid="desktop-main">
              <AppMainRegion isDesktop>Desktop Content</AppMainRegion>
            </AppContainerDesktopMain>
          </AppContainerLayout>
        </AppContainerRoot>
        <AppContainerRoot>
          <AppContainerLayout variant="browser" data-testid="browser-layout">
            <AppContainerBannerSlot data-testid="browser-banner">
              Sync notice
            </AppContainerBannerSlot>
            <AppContainerBody data-testid="browser-body">
              <aside>Sidebar</aside>
              <AppMainRegion>Browser Content</AppMainRegion>
            </AppContainerBody>
          </AppContainerLayout>
        </AppContainerRoot>
      </MyoxusUIProvider>,
    );

    const desktopLayout = screen.getByTestId("desktop-layout");
    const desktopBanner = screen.getByTestId("desktop-banner");
    const desktopMain = screen.getByTestId("desktop-main");
    expect(desktopLayout.style.flexDirection).toBe("column");
    expect(desktopBanner.getAttribute("data-myoxus-ui-role")).toBe(
      "app-container-banner-slot",
    );
    expect(desktopMain.style.flexDirection).toBe("row");
    expect(desktopMain.style.height).toBe("");

    const browserLayout = screen.getByTestId("browser-layout");
    const browserBanner = screen.getByTestId("browser-banner");
    const browserBody = screen.getByTestId("browser-body");
    expect(browserLayout.style.flexDirection).toBe("column");
    expect(browserBanner.getAttribute("data-myoxus-ui-role")).toBe(
      "app-container-banner-slot",
    );
    expect(browserBody.getAttribute("data-myoxus-ui-role")).toBe(
      "app-container-body",
    );
    expect(browserBody.style.flexDirection).toBe("row");
  });

  test("resizes shell panes by keyboard without unmounting their content", () => {
    const onSizeChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <Splitter onSizeChange={onSizeChange}>
          <Splitter.Pane defaultSize={50} min={20}>
            Main
          </Splitter.Pane>
          <Splitter.Pane defaultSize={50} min={20}>
            Details
          </Splitter.Pane>
        </Splitter>
      </MyoxusUIProvider>,
    );
    fireEvent.keyDown(screen.getByRole("separator"), { key: "ArrowRight" });
    expect(onSizeChange).toHaveBeenLastCalledWith([51, 49]);
    expect(screen.getByText("Main")).not.toBeNull();
    expect(screen.getByText("Details")).not.toBeNull();
  });

  test("skip-to-content link targets and focuses the semantic main landmark", () => {
    render(
      <MyoxusUIProvider>
        <AppContainerRoot>
          <AppContainerLayout variant="browser">
            <AppSkipToContentLink>Skip to main content</AppSkipToContentLink>
            <AppContainerBody>
              <AppMainRegion>Primary content</AppMainRegion>
            </AppContainerBody>
          </AppContainerLayout>
        </AppContainerRoot>
      </MyoxusUIProvider>,
    );

    const link = screen.getByRole("link", { name: "Skip to main content" });
    const main = screen.getByRole("main");
    expect(link.getAttribute("href")).toBe(`#${main.id}`);
    fireEvent.click(link);
    expect(document.activeElement).toBe(main);
  });

  test("NotFoundPage and NoPermissionOrNotFound avoid duplicate main landmarks", () => {
    const { rerender } = render(
      <MyoxusUIProvider>
        <AppMainRegion>
          <NotFoundPage onBack={vi.fn()} onSignOut={vi.fn()} />
        </AppMainRegion>
      </MyoxusUIProvider>,
    );
    expect(screen.getAllByRole("main")).toHaveLength(1);

    rerender(
      <MyoxusUIProvider>
        <NoPermissionOrNotFound
          onBack={vi.fn()}
          onSignOut={vi.fn()}
          signInComponent={<SignInPageContainer>Sign in</SignInPageContainer>}
        />
      </MyoxusUIProvider>,
    );
    expect(screen.getAllByRole("main")).toHaveLength(1);

    rerender(
      <MyoxusUIProvider>
        <AppMainRegion>
          <NoPermissionOrNotFound
            onBack={vi.fn()}
            onSignOut={vi.fn()}
            signInComponent={<SignInPageContainer>Sign in</SignInPageContainer>}
          />
        </AppMainRegion>
      </MyoxusUIProvider>,
    );
    expect(screen.getAllByRole("main")).toHaveLength(1);
  });

  test("SpotlightRoot routes aria-label onto its dialog and SpotlightAction syncs DOM id", () => {
    const [store, actions] = createSpotlight();
    actions.open();

    const { rerender } = render(
      <MyoxusUIProvider>
        <SpotlightRoot
          store={store}
          aria-label="Quick search"
          withinPortal={false}
          transitionProps={{ duration: 0 }}
        >
          <SpotlightActionsList>
            <SpotlightAction id="cmd-new-doc" label="New page" />
          </SpotlightActionsList>
        </SpotlightRoot>
      </MyoxusUIProvider>,
    );

    const root = document.querySelector(".mantine-Spotlight-root");
    expect(root?.hasAttribute("aria-label")).toBe(false);
    const dialog = screen.getByRole("dialog", { name: "Quick search" });
    expect(dialog).not.toBeNull();
    expect(document.getElementById("cmd-new-doc")?.textContent).toContain(
      "New page",
    );

    rerender(
      <MyoxusUIProvider>
        <SpotlightRoot
          store={store}
          aria-label="Quick search"
          withinPortal={false}
          transitionProps={{ duration: 0 }}
        >
          <SpotlightActionsList>
            <SpotlightAction label="New page" />
          </SpotlightActionsList>
        </SpotlightRoot>
      </MyoxusUIProvider>,
    );
    expect(document.getElementById("cmd-new-doc")).toBeNull();
  });

  test("Drawer routes aria-label onto its dialog content rather than the outer root div", () => {
    render(
      <MyoxusUIProvider>
        <Drawer opened aria-label="Row details" onClose={vi.fn()}>
          Drawer body
        </Drawer>
      </MyoxusUIProvider>,
    );

    const root = document.querySelector(".mantine-Drawer-root");
    expect(root?.hasAttribute("aria-label")).toBe(false);
    expect(screen.getByRole("dialog", { name: "Row details" })).not.toBeNull();
  });
});
