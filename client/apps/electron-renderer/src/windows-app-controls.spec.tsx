// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { DesktopApi } from "@myoxus/core/modules/desktop-api/entities/desktop-api";
import { DesktopApiProvider } from "@myoxus/core/modules/desktop-api/provider";
import { DesktopApiService } from "@myoxus/core/modules/desktop-api/service/desktop-api";
import { Framework, FrameworkRoot } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { WindowsAppControls } from "./windows-app-controls";

function createTestDesktopApi(options: {
  initialFullScreen?: Promise<boolean>;
  initialMaximized?: Promise<boolean>;
}) {
  let emitMaximized: ((value: boolean) => void) | undefined;
  let emitFullScreen: ((value: boolean) => void) | undefined;
  const handleMinimizeApp = vi.fn(async () => undefined);
  const handleMaximizeApp = vi.fn(async () => undefined);
  const handleCloseApp = vi.fn(async () => undefined);

  const framework = new Framework();
  framework
    .impl(DesktopApiProvider, {
      appInfo: { windowName: "main", viewId: "app-test" },
      handler: {
        ui: {
          handleCloseApp,
          handleMaximizeApp,
          handleMinimizeApp,
          isActiveTab: vi.fn(async () => true),
          isFullScreen: vi.fn(
            () => options.initialFullScreen ?? Promise.resolve(false),
          ),
          isMaximized: vi.fn(
            () => options.initialMaximized ?? Promise.resolve(false),
          ),
        },
      },
      events: {
        ui: {
          onActiveTabChanged: vi.fn(() => () => {}),
          onAuthenticationRequest: vi.fn(() => () => {}),
          onFullScreen: vi.fn((cb: (value: boolean) => void) => {
            emitFullScreen = cb;
            return () => {
              emitFullScreen = undefined;
            };
          }),
          onMaximized: vi.fn((cb: (value: boolean) => void) => {
            emitMaximized = cb;
            return () => {
              emitMaximized = undefined;
            };
          }),
        },
      },
      sharedStorage: {},
    } as unknown as DesktopApiProvider)
    .entity(DesktopApi, [DesktopApiProvider])
    .service(DesktopApiService, [DesktopApi]);

  return {
    emitFullScreen: (value: boolean) => emitFullScreen?.(value),
    emitMaximized: (value: boolean) => emitMaximized?.(value),
    frameworkProvider: framework.provider(),
    handleCloseApp,
    handleMaximizeApp,
    handleMinimizeApp,
  };
}

afterEach(() => {
  cleanup();
});

describe("WindowsAppControls", () => {
  test("adopts an initially maximized snapshot without requiring a live event", async () => {
    const initialMaximized = Promise.withResolvers<boolean>();
    const ctx = createTestDesktopApi({
      initialMaximized: initialMaximized.promise,
      initialFullScreen: Promise.resolve(false),
    });

    render(
      <FrameworkRoot framework={ctx.frameworkProvider}>
        <MyoxusUIProvider>
          <WindowsAppControls />
        </MyoxusUIProvider>
      </FrameworkRoot>,
    );

    const maximize = document.querySelector<HTMLButtonElement>(
      '[data-myoxus-ui-role="app-window-control:maximize"]',
    )!;
    expect(maximize.dataset.windowState).toBe("normal");
    const normalLabel = maximize.getAttribute("aria-label");

    await act(async () => {
      initialMaximized.resolve(true);
      await Promise.resolve();
    });

    expect(maximize.dataset.windowState).toBe("expanded");
    expect(maximize.getAttribute("aria-label")).not.toBe(normalLabel);
  });

  test("lets live events supersede stale reads, handles fullscreen, and routes actions", async () => {
    const initialMaximized = Promise.withResolvers<boolean>();
    const ctx = createTestDesktopApi({
      initialMaximized: initialMaximized.promise,
      initialFullScreen: Promise.resolve(false),
    });

    render(
      <FrameworkRoot framework={ctx.frameworkProvider}>
        <MyoxusUIProvider>
          <WindowsAppControls />
        </MyoxusUIProvider>
      </FrameworkRoot>,
    );

    const minimize = document.querySelector<HTMLButtonElement>(
      '[data-myoxus-ui-role="app-window-control:minimize"]',
    )!;
    const maximize = document.querySelector<HTMLButtonElement>(
      '[data-myoxus-ui-role="app-window-control:maximize"]',
    )!;
    const close = document.querySelector<HTMLButtonElement>(
      '[data-myoxus-ui-role="app-window-control:close"]',
    )!;

    expect(maximize.dataset.windowState).toBe("normal");
    const normalLabel = maximize.getAttribute("aria-label");

    // Live event supersedes a slower initial snapshot.
    await act(async () => {
      ctx.emitMaximized(true);
      initialMaximized.resolve(false);
      await Promise.resolve();
    });
    expect(maximize.dataset.windowState).toBe("expanded");
    expect(maximize.getAttribute("aria-label")).not.toBe(normalLabel);

    // Fullscreen also reports expanded restore state even when unmaximized.
    await act(async () => {
      ctx.emitMaximized(false);
      ctx.emitFullScreen(true);
    });
    expect(maximize.dataset.windowState).toBe("expanded");

    await act(async () => {
      ctx.emitFullScreen(false);
    });
    expect(maximize.dataset.windowState).toBe("normal");

    fireEvent.click(minimize);
    fireEvent.click(maximize);
    fireEvent.click(close);
    expect(ctx.handleMinimizeApp).toHaveBeenCalledTimes(1);
    expect(ctx.handleMaximizeApp).toHaveBeenCalledTimes(1);
    expect(ctx.handleCloseApp).toHaveBeenCalledTimes(1);
    expect(screen.getAllByRole("button")).toHaveLength(3);
  });
});
