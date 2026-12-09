// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { Framework, FrameworkRoot } from "@myoxus/infra";
import {
  DocumentStatusBarSurface,
  WorkbenchContextPanelSurface,
  WorkbenchRouteFooter,
  WorkbenchRouteHeader,
  WorkbenchRouteRoot,
  WorkbenchRouteSurface,
} from "@myoxus/ui-facade";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { ViewService } from "../../services/view";
import {
  useHasViewFooter,
  ViewFooter,
  ViewFooterTarget,
  ViewIslandRegistryProvider,
} from "../view-islands";

const originalMatchMedia = window.matchMedia;

function setCompactViewport(compact: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn((query: string): MediaQueryList => ({
      matches: compact && query.includes("max-width"),
      media: query,
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => true,
    })),
  });
}

function CompactPanelHarness() {
  const [opened, setOpened] = useState(true);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  return (
    <>
      <button ref={triggerRef} type="button">
        Context trigger
      </button>
      <WorkbenchContextPanelSurface
        closeButtonLabel="Close context tools"
        drawerTitle="Context tools"
        opened={opened}
        onOpenChange={setOpened}
        returnFocusRef={triggerRef}
      >
        Context
      </WorkbenchContextPanelSurface>
    </>
  );
}

describe("Workbench surface scroll and context contract", () => {
  afterEach(() => {
    cleanup();
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: originalMatchMedia,
    });
  });

  test("owns one outer ScrollArea and no rail DOM while context is closed", () => {
    setCompactViewport(false);
    render(
      <MyoxusUIProvider>
        <WorkbenchRouteSurface
          context={
            <WorkbenchContextPanelSurface
              closeButtonLabel="Close"
              drawerTitle="Context tools"
              opened={false}
              onOpenChange={() => undefined}
            >
              Context
            </WorkbenchContextPanelSurface>
          }
          contextVisible={false}
        >
          <main>Main</main>
        </WorkbenchRouteSurface>
      </MyoxusUIProvider>,
    );

    expect(document.querySelectorAll(".mantine-ScrollArea-root")).toHaveLength(
      1,
    );
    expect(screen.getByText("Main")).not.toBeNull();
    expect(
      document.querySelector(
        '[data-myoxus-ui-role="workbench-context-panel-shell"]',
      ),
    ).toBeNull();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  test("renders an intrinsic desktop rail inside the same Grid", () => {
    setCompactViewport(false);
    render(
      <MyoxusUIProvider>
        <WorkbenchRouteSurface
          context={
            <WorkbenchContextPanelSurface
              closeButtonLabel="Close"
              drawerTitle="Context tools"
              opened
              onOpenChange={() => undefined}
            >
              Context
            </WorkbenchContextPanelSurface>
          }
          contextVisible
        >
          <main>Main</main>
        </WorkbenchRouteSurface>
      </MyoxusUIProvider>,
    );

    const rail = document.querySelector(
      '[data-myoxus-ui-role="workbench-context-panel-rail"]',
    );
    expect(rail).not.toBeNull();
    expect(rail?.getAttribute("style")).toContain("position: sticky");
    expect(rail?.getAttribute("style")).not.toContain("height: 100%");
    expect(document.querySelectorAll(".mantine-ScrollArea-root")).toHaveLength(
      2,
    );
    const toolScrollArea = document.querySelector(
      '[data-myoxus-ui-role="workbench-context-panel-surface"]',
    );
    expect(toolScrollArea?.getAttribute("style")).toContain(
      "max-height: calc(100cqh - var(--mantine-spacing-xs) * 2)",
    );
    expect(
      toolScrollArea?.querySelector(
        '[data-myoxus-ui-role="workbench-tool-scroll-content"]',
      ),
    ).not.toBeNull();
  });

  test("uses a titled compact Drawer and focuses its close control", () => {
    setCompactViewport(true);
    render(
      <MyoxusUIProvider>
        <CompactPanelHarness />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByRole("dialog", { name: "Context tools" }),
    ).not.toBeNull();
    const close = screen.getByRole("button", { name: "Close context tools" });
    expect(close.getAttribute("data-autofocus")).toBe("true");
    expect(
      document.querySelector(
        '[data-myoxus-ui-role="workbench-context-panel-shell"]',
      ),
    ).toBeNull();

    fireEvent.click(close);
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "Context trigger" }),
    );
  });

  test("keeps ViewFooter outside WorkbenchRouteSurface across context-panel toggles and unmounts cleanly", () => {
    setCompactViewport(false);
    const framework = new Framework();
    framework.service(
      ViewService,
      () =>
        ({
          view: { id: "view-footer-test" },
        }) as unknown as ViewService,
    );
    const provider = framework.provider();

    function RouteFooterHarness() {
      const [contextVisible, setContextVisible] = useState(true);
      const [showFooter, setShowFooter] = useState(true);
      const hasFooter = useHasViewFooter("view-footer-test");

      return (
        <WorkbenchRouteRoot data-testid="route-root">
          <WorkbenchRouteHeader data-testid="route-header">
            <button
              type="button"
              onClick={() => setContextVisible((prev) => !prev)}
            >
              Toggle context
            </button>
            <button
              type="button"
              onClick={() => setShowFooter((prev) => !prev)}
            >
              Toggle footer
            </button>
          </WorkbenchRouteHeader>
          {showFooter ? (
            <ViewFooter>
              <DocumentStatusBarSurface data-testid="status-bar-surface">
                <span>859 words</span>
              </DocumentStatusBarSurface>
            </ViewFooter>
          ) : null}
          <WorkbenchRouteSurface
            data-testid="route-surface"
            context={
              <WorkbenchContextPanelSurface
                closeButtonLabel="Close"
                drawerTitle="Context tools"
                opened={contextVisible}
                onOpenChange={setContextVisible}
              >
                <span>Sidecard content</span>
              </WorkbenchContextPanelSurface>
            }
            contextVisible={contextVisible}
          >
            <main>Document body</main>
          </WorkbenchRouteSurface>
          {hasFooter ? (
            <WorkbenchRouteFooter data-testid="route-footer">
              <ViewFooterTarget viewId="view-footer-test" />
            </WorkbenchRouteFooter>
          ) : null}
        </WorkbenchRouteRoot>
      );
    }

    render(
      <FrameworkRoot framework={provider}>
        <MyoxusUIProvider>
          <ViewIslandRegistryProvider>
            <RouteFooterHarness />
          </ViewIslandRegistryProvider>
        </MyoxusUIProvider>
      </FrameworkRoot>,
    );

    const surface = screen.getByTestId("route-surface");
    const footer = screen.getByTestId("route-footer");
    const statusBar = screen.getByTestId("status-bar-surface");

    expect(footer.tagName).toBe("FOOTER");
    expect(footer.contains(statusBar)).toBe(true);
    expect(surface.contains(footer)).toBe(false);
    expect(surface.contains(statusBar)).toBe(false);
    expect(statusBar.getAttribute("style") ?? "").not.toContain(
      "position: sticky",
    );
    expect(screen.getByText("859 words")).not.toBeNull();

    // Closing the context panel must not unmount, move, or re-parent the footer.
    fireEvent.click(screen.getByRole("button", { name: "Toggle context" }));
    expect(screen.getByTestId("route-footer")).toBe(footer);
    expect(screen.getByText("859 words")).not.toBeNull();
    expect(
      document.querySelector(
        '[data-myoxus-ui-role="workbench-context-panel-shell"]',
      ),
    ).toBeNull();

    // Unmounting ViewFooter removes WorkbenchRouteFooter completely (0px chrome).
    fireEvent.click(screen.getByRole("button", { name: "Toggle footer" }));
    expect(screen.queryByTestId("route-footer")).toBeNull();
    expect(document.querySelector("footer")).toBeNull();
  });
});
