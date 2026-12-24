// SPDX-License-Identifier: AGPL-3.0-or-later

import { createHash } from "node:crypto";
import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";

import type { ClientHandler } from "@myoxus/desktop-api-contract";
import { expect, test, type TestInfo } from "@playwright/test";

import {
  assertBundledLogo,
  isInitialLogoAbort,
  assertPackagedElectronClassification,
  classifyRuntimeEvents,
  closeElectron,
  launchPackagedElectron,
  type PackagedElectronRuntime,
  type PackagedRenderer,
  type PackagedWindowState,
  removeDirectory,
  type RuntimeEvent,
  WINDOW_TIMEOUT,
} from "../fixtures/packaged-runtime";
import { startLinuxUpdateFeedServer } from "../fixtures/update-feed-server";

const REPO_ROOT = path.resolve(__dirname, "../../../../..");
const PHASE_OUTPUT = path.join(
  REPO_ROOT,
  "output/electron-build/P-ELECTRON-BUILD-04",
);
const PROFILE_ROOT = path.join(PHASE_OUTPUT, "profiles");
const RUNTIME_ROOT = path.join(PHASE_OUTPUT, "runtime");
const SCREENSHOT_ROOT = path.join(PHASE_OUTPUT, "screenshots");

const MAIN_VIEWPORT = { width: 1280, height: 800 } as const;
const MAXIMIZED_VIEWPORT = { width: 1440, height: 900 } as const;
const THEMES = ["light", "dark", "system"] as const;

type Theme = (typeof THEMES)[number];
type WindowState = "maximized" | "normal";

type CaptureRecord = {
  effectiveTheme: "dark" | "light";
  screenshot: string;
  sha256: string;
  state: WindowState;
  theme: Theme;
  url: string;
  viewport: { height: number; width: number };
  window: PackagedWindowState;
};

function sha256(content: Buffer): string {
  return createHash("sha256").update(content).digest("hex");
}

function profileDirectory(testInfo: TestInfo, theme: Theme): string {
  const key = createHash("sha256")
    .update(testInfo.testId)
    .digest("hex")
    .slice(0, 12);
  return path.join(PROFILE_ROOT, `${theme}-${key}`);
}

async function removeFile(file: string): Promise<void> {
  await rm(file, { force: true });
}

async function prepareThemeOutput(
  profile: string,
  runtimeDirectory: string,
  theme: Theme,
): Promise<void> {
  await Promise.all([
    removeDirectory(profile),
    removeDirectory(`${profile}-normal`),
    removeDirectory(`${profile}-maximized`),
  ]);
  await removeDirectory(runtimeDirectory);
  await Promise.all(
    (["normal", "maximized"] as const).flatMap((state) => {
      const file = path.join(
        SCREENSHOT_ROOT,
        `${theme}-${state}-${state === "normal" ? "1280x800" : "1440x900"}.png`,
      );
      return [
        removeFile(file),
        removeFile(file.replace(/\.png$/, ".repeat.png")),
      ];
    }),
  );
  await mkdir(SCREENSHOT_ROOT, { recursive: true });
}

async function seedMainWindowState(
  profile: string,
  state: WindowState,
): Promise<void> {
  const file = path.join(profile, "global-state.json");
  let persisted: Record<string, unknown> = {};
  try {
    persisted = JSON.parse(await readFile(file, "utf8")) as Record<
      string,
      unknown
    >;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
  const viewport = state === "normal" ? MAIN_VIEWPORT : MAXIMIZED_VIEWPORT;
  persisted.tabViewsMetaSchema = {
    activeWorkbenchId: "app-strip-0",
    workbenches: Array.from({ length: 9 }, (_, i) => ({
      id: "app-strip-" + i,
      basename: "/",
      pinned: i < 2,
      activeViewIndex: 0,
      views: Array.from({ length: i === 1 ? 2 : i === 4 ? 4 : 1 }, (_, j) => ({
        id: "view-" + i + "-" + j,
        iconName: j % 2 ? "edgeless" : "page",
        title:
          i === 3
            ? undefined
            : "Projektplanung für das nächste Geschäftsjahr – " + i + " / " + j,
        path: { pathname: "/sign-in" },
      })),
    })),
  };
  persisted.mainWindowState = {
    bounds: {
      height: viewport.height,
      width: viewport.width,
      x: state === "normal" ? 80 : 0,
      y: state === "normal" ? 50 : 0,
    },
    isFullScreen: false,
    isMaximized: state === "maximized",
  };
  await writeFile(file, `${JSON.stringify(persisted, null, 2)}\n`, {
    mode: 0o600,
  });
}

// Restore real sign-in surfaces without a server or a second profile owner.
// CDP input exercises the packaged renderer, not OS-level non-client hit tests.
async function exerciseTabStrip(runtime: PackagedElectronRuntime) {
  const page = runtime.page;
  await expect
    .poll(
      () =>
        page.evaluate(
          () =>
            document.querySelectorAll('[data-testid="workbench-tab"]').length,
        ),
      { timeout: WINDOW_TIMEOUT },
    )
    .toBe(9);
  await assertBundledLogo(page);
  const target = await page.evaluate(async () => {
    await document.fonts.ready;
    const pins = document.querySelectorAll(
      '[data-testid="workbench-tab"][data-pinned="true"]',
    );
    const panes = [...pins].flatMap((pin) => [
      ...pin.querySelectorAll('[data-testid="split-view-label"]'),
    ]);
    const points = panes.map((button) => {
      const hit = button.getBoundingClientRect();
      const icon = button
        .querySelector('[data-myoxus-ui-role="app-tab-strip-view-icon"]')
        ?.getBoundingClientRect();
      if (
        !icon ||
        icon.width <= 0 ||
        icon.height <= 0 ||
        icon.left < hit.left ||
        icon.right > hit.right ||
        Math.abs(icon.left + icon.right - hit.left - hit.right) > 1
      )
        throw new Error("Pinned icon outside its centered target");
      // Probe the last complete physical pixel inside the target. At a
      // fractional scale one CSS pixel can round onto the adjacent scroll bar.
      const lastPixel = (edge: number) =>
        (Math.floor(edge * devicePixelRatio) - 1) / devicePixelRatio;
      const x = lastPixel(icon.right),
        y = icon.top + icon.height / 2;
      if (
        !button.contains(document.elementFromPoint(x, y)) ||
        !button.contains(document.elementFromPoint(x, lastPixel(hit.bottom)))
      )
        throw new Error("Pinned tab hit intercepted");
      return { x, y };
    });
    if (
      points.length !== 3 ||
      [...pins].some((pin) =>
        pin.querySelector('[data-myoxus-ui-role="app-tab-strip-close-slot"]'),
      )
    )
      throw new Error("Invalid pinned split layout");
    return points[2];
  });
  await page.movePointer(target.x, target.y);
  await page.clickAt(target.x, target.y);
  const split = await runtime.findRenderer(
    (id) => id.active && id.viewId === "app-strip-1",
    "selected second pin",
  );
  await expect
    .poll(
      () =>
        split.evaluate(async () => {
          const { ui } = (
            window as unknown as Window & { __apis: ClientHandler }
          ).__apis;
          const active = (await ui.getTabsStatus()).find((tab) => tab.active);
          return [active?.id, active?.activeViewIndex, active?.ready];
        }),
      { timeout: WINDOW_TIMEOUT },
    )
    .toEqual(["app-strip-1", 1, true]);
  await assertBundledLogo(split);
  await split.evaluate(() =>
    (window as unknown as Window & { __apis: ClientHandler }).__apis.ui.showTab(
      "app-strip-8",
    ),
  );
  const last = await runtime.findRenderer(
    (id) => id.active && id.viewId === "app-strip-8",
    "selected last tab",
  );
  async function expectVisible(index: number) {
    await expect
      .poll(
        () =>
          last.evaluate((index) => {
            const rail = document
              .querySelector('[data-myoxus-ui-role="app-tab-strip-list"]')
              ?.getBoundingClientRect();
            const tab = document.querySelectorAll(
              '[data-testid="workbench-tab"]',
            )[index];
            const selected = tab?.querySelector('[aria-current="page"]');
            const close = tab?.querySelector(
              '[data-testid="close-tab-button"]',
            );
            if (!rail || !selected || !close) return false;
            const bounds = tab.getBoundingClientRect();
            const button = close.getBoundingClientRect();
            return (
              bounds.left >= rail.left - 0.5 &&
              bounds.right <= rail.right + 0.5 &&
              button.width > 0 &&
              button.right <= bounds.right + 0.5 &&
              selected.getBoundingClientRect().right <= button.left + 0.5
            );
          }, index),
        { timeout: WINDOW_TIMEOUT },
      )
      .toBe(true);
  }
  await assertBundledLogo(last);
  await expectVisible(8);
  await last.evaluate(() =>
    (window as unknown as Window & { __apis: ClientHandler }).__apis.ui.moveTab(
      "app-strip-8",
      "app-strip-2",
      "left",
    ),
  );
  await expectVisible(2);
  expect(
    await last.evaluate(async () => {
      const { ui } = (window as unknown as Window & { __apis: ClientHandler })
        .__apis;
      const tabs = await ui.getTabsStatus();
      return [tabs[2].id, tabs.find((t) => t.active)?.id];
    }),
  ).toEqual(["app-strip-8", "app-strip-8"]);
  return last;
}

async function assertPlatformChrome(
  page: PackagedRenderer,
  platform: NodeJS.Platform,
): Promise<void> {
  const collectReport = () =>
    page.evaluate(async () => {
      const api = (window as unknown as Window & { __apis: ClientHandler })
        .__apis.ui;
      const isMaximized = (await api.isMaximized()) === true;
      const isFullScreen = (await api.isFullScreen()) === true;
      const strip = document
        .querySelector('[data-myoxus-ui-role="app-tab-strip"]')
        ?.getBoundingClientRect();
      const leading = document.querySelector<HTMLElement>(
        '[data-myoxus-ui-role="app-tab-strip-leading"]',
      );
      const list = document
        .querySelector('[data-myoxus-ui-role="app-tab-strip-list"]')
        ?.getBoundingClientRect();
      const addButton = document
        .querySelector('[data-testid="add-tab-view-button"]')
        ?.getBoundingClientRect();
      const actionButtons = document.querySelectorAll(
        '[data-myoxus-ui-role="app-tab-strip-action-button"]',
      );
      const rightSidebarButton = document
        .querySelector(
          '[data-myoxus-ui-role="app-tab-strip-action-button"]:not([data-testid="add-tab-view-button"])',
        )
        ?.getBoundingClientRect();
      const winControls = document.querySelector(
        '[data-myoxus-ui-role="app-window-controls"]',
      );
      const winPlaceholder = document
        .querySelector(
          '[data-myoxus-ui-role="app-tab-strip-windows-controls-placeholder"]',
        )
        ?.getBoundingClientRect();
      const winButtons = (["minimize", "maximize", "close"] as const).map(
        (role) => {
          const el = document.querySelector<HTMLElement>(
            `[data-myoxus-ui-role="app-window-control:${role}"]`,
          );
          return el
            ? {
                ariaLabel: el.getAttribute("aria-label") ?? "",
                rect: el.getBoundingClientRect(),
                role,
                windowState: el.dataset.windowState ?? null,
              }
            : null;
        },
      );
      const reserveRaw = getComputedStyle(
        document.documentElement,
      ).getPropertyValue("--myoxus-traffic-light-reserve");
      const leadingPaddingLeft = leading
        ? parseFloat(getComputedStyle(leading).paddingLeft)
        : 0;
      const clippedControls = [
        ...document.querySelectorAll(
          '[data-myoxus-ui-role="app-tab-strip-action-button"], [data-myoxus-ui-role="app-window-controls"] button, [data-testid="connect-standalone-button"], [data-testid="continue-login-button"]',
        ),
      ]
        .map((el) => {
          const r = el.getBoundingClientRect();
          return {
            bottom: r.bottom,
            height: r.height,
            left: r.left,
            right: r.right,
            role:
              el.getAttribute("data-myoxus-ui-role") ??
              el.getAttribute("data-testid") ??
              el.tagName,
            top: r.top,
            width: r.width,
          };
        })
        .filter(
          (r) =>
            r.width > 0 &&
            r.height > 0 &&
            (r.left < -0.5 ||
              r.top < -0.5 ||
              r.right > innerWidth + 0.5 ||
              r.bottom > innerHeight + 0.5),
        );
      return {
        actionButtonCount: actionButtons.length,
        addButton: addButton
          ? {
              left: addButton.left,
              right: addButton.right,
              width: addButton.width,
            }
          : null,
        clippedControls,
        hasWinControls: winControls !== null,
        innerHeight,
        innerWidth,
        isFullScreen,
        isMaximized,
        leadingPaddingLeft,
        list: list
          ? { left: list.left, right: list.right, width: list.width }
          : null,
        reservePx: parseFloat(reserveRaw) || 0,
        rightSidebarButton: rightSidebarButton
          ? {
              left: rightSidebarButton.left,
              right: rightSidebarButton.right,
              width: rightSidebarButton.width,
            }
          : null,
        strip: strip ? { height: strip.height, width: strip.width } : null,
        winButtons: winButtons.map((b) =>
          b
            ? {
                ariaLabel: b.ariaLabel,
                left: b.rect.left,
                right: b.rect.right,
                role: b.role,
                width: b.rect.width,
                windowState: b.windowState,
              }
            : null,
        ),
        winPlaceholder: winPlaceholder
          ? {
              left: winPlaceholder.left,
              right: winPlaceholder.right,
              width: winPlaceholder.width,
            }
          : null,
      };
    });

  if (platform === "win32") {
    // Allow freshly mounted tabs to converge their async isMaximized/isFullScreen snapshot.
    await expect
      .poll(
        async () => {
          const snapshot = await collectReport();
          const maximize = snapshot.winButtons[1];
          const expectedState =
            snapshot.isMaximized || snapshot.isFullScreen
              ? "expanded"
              : "normal";
          return maximize?.windowState === expectedState;
        },
        {
          message:
            "Windows caption maximize control must converge to actual window state",
          timeout: WINDOW_TIMEOUT,
        },
      )
      .toBe(true);
  }

  const report = await collectReport();
  expect(report.innerWidth).toBeGreaterThanOrEqual(640);
  expect(report.innerHeight).toBeGreaterThanOrEqual(480);
  expect(report.strip).not.toBeNull();
  expect(Math.abs(report.strip!.width - report.innerWidth)).toBeLessThanOrEqual(
    1.5,
  );
  expect(report.actionButtonCount).toBe(2);
  expect(report.rightSidebarButton).not.toBeNull();
  expect(report.clippedControls).toEqual([]);

  if (platform === "darwin") {
    expect(report.hasWinControls).toBe(false);
    if (!report.isFullScreen) {
      expect(report.reservePx).toBeGreaterThan(0);
      expect(report.leadingPaddingLeft).toBeGreaterThanOrEqual(
        report.reservePx,
      );
      expect(report.list!.left).toBeGreaterThanOrEqual(report.reservePx);
    }
  } else if (platform === "win32") {
    expect(report.hasWinControls).toBe(true);
    expect(report.winPlaceholder).not.toBeNull();
    expect(report.winButtons.every((b) => b !== null && b.width > 0)).toBe(
      true,
    );
    const [minimize, maximize, close] = report.winButtons as NonNullable<
      (typeof report.winButtons)[number]
    >[];
    expect(minimize.ariaLabel.length).toBeGreaterThan(0);
    expect(maximize.ariaLabel.length).toBeGreaterThan(0);
    expect(close.ariaLabel.length).toBeGreaterThan(0);
    expect(maximize.windowState).toBe(
      report.isMaximized || report.isFullScreen ? "expanded" : "normal",
    );
    const totalControlsWidth = minimize.width + maximize.width + close.width;
    expect(
      Math.abs(totalControlsWidth - report.winPlaceholder!.width),
    ).toBeLessThanOrEqual(1.5);
    expect(report.rightSidebarButton!.right).toBeLessThanOrEqual(
      minimize.left + 0.5,
    );
    expect(report.addButton!.right).toBeLessThanOrEqual(minimize.left + 0.5);
    expect(report.list!.right).toBeLessThanOrEqual(minimize.left + 0.5);
  } else {
    expect(report.hasWinControls).toBe(false);
  }
}

async function setTheme(
  page: PackagedRenderer,
  theme: Theme,
): Promise<"dark" | "light"> {
  await page.evaluate(async (requestedTheme) => {
    const api = (
      window as Window & {
        __apis?: {
          ui?: {
            handleThemeChange?: (
              theme: "dark" | "light" | "system",
            ) => Promise<void>;
          };
        };
      }
    ).__apis?.ui;
    if (!api?.handleThemeChange) {
      throw new Error("Desktop theme IPC is unavailable");
    }
    await api.handleThemeChange(requestedTheme);
  }, theme);
  await page.emulateColorScheme(theme === "system" ? null : theme);

  let effectiveTheme: "dark" | "light" = "light";
  await expect
    .poll(
      async () => {
        effectiveTheme = await page.evaluate(() =>
          matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light",
        );
        return theme === "system" || effectiveTheme === theme;
      },
      { timeout: WINDOW_TIMEOUT },
    )
    .toBe(true);
  return effectiveTheme;
}

async function stabilizeRenderer(page: PackagedRenderer): Promise<void> {
  await page.evaluate(async () => {
    const style = document.createElement("style");
    style.dataset.releaseSmoke = "stability";
    style.textContent =
      "*,*::before,*::after{animation-delay:0s!important;animation-duration:0s!important;caret-color:transparent!important;transition:none!important}";
    document.head.append(style);
    await document.fonts.ready;
    // A hidden macOS WebContents may suspend requestAnimationFrame even
    // after a capture. Flush layout and synchronize against actual compositor
    // frames instead. The repeated PNGs below still have to match exactly.
    document.documentElement.getBoundingClientRect();
  });
  await page.captureScreenshot();
}

async function captureWindow(
  runtime: PackagedElectronRuntime,
  theme: Theme,
  effectiveTheme: "dark" | "light",
  state: WindowState,
): Promise<CaptureRecord> {
  const viewport = state === "normal" ? MAIN_VIEWPORT : MAXIMIZED_VIEWPORT;
  const window = await runtime.page.evaluate(async (requestedState) => {
    const api = (
      globalThis as typeof globalThis & {
        __apis?: {
          ui?: { isMaximized?: () => Promise<boolean | undefined> };
        };
      }
    ).__apis?.ui;
    if (!api?.isMaximized) {
      throw new Error("Desktop window-state IPC is unavailable");
    }
    const isMaximized = (await api.isMaximized()) === true;
    return {
      bounds: {
        height: outerHeight || innerHeight,
        left: screenX,
        top: screenY,
        width: outerWidth || innerWidth,
        windowState: isMaximized ? "maximized" : "normal",
      },
      boundsSource: outerWidth && outerHeight ? "window" : "content",
      isMaximized,
      maximizationMode:
        requestedState === "maximized" && !isMaximized
          ? ("work-area-fallback" as const)
          : ("native" as const),
    };
  }, state);
  if (state === "normal") {
    expect(window.isMaximized).toBe(false);
    expect(window.bounds.windowState).toBe("normal");
  } else {
    expect(
      window.isMaximized || window.maximizationMode === "work-area-fallback",
    ).toBe(true);
    if (window.boundsSource === "content")
      expect(window.isMaximized).toBe(true);
    expect(window.bounds.width).toBeGreaterThanOrEqual(1200);
    expect(window.bounds.height).toBeGreaterThanOrEqual(700);
  }

  await stabilizeRenderer(runtime.page);
  let screenshot = await runtime.page.captureScreenshot();
  let screenshotHash = sha256(screenshot);
  let repeated = screenshot;
  let repeatedHash = screenshotHash;
  let stable = false;
  for (let attempt = 0; attempt < 40; attempt += 1) {
    await delay(250);
    repeated = await runtime.page.captureScreenshot();
    repeatedHash = sha256(repeated);
    if (screenshotHash === repeatedHash) {
      stable = true;
      break;
    }
    screenshot = repeated;
    screenshotHash = repeatedHash;
  }

  const relativeScreenshot = path.join(
    "screenshots",
    `${theme}-${state}-${viewport.width}x${viewport.height}.png`,
  );
  const screenshotPath = path.join(PHASE_OUTPUT, relativeScreenshot);
  await writeFile(screenshotPath, screenshot);
  expect(
    screenshot.byteLength,
    "Electron screenshot is unexpectedly empty",
  ).toBeGreaterThan(20_000);
  if (!stable) {
    await writeFile(screenshotPath.replace(/\.png$/, ".repeat.png"), repeated);
    throw new Error(
      `Non-deterministic Electron screenshot for ${theme}/${state}: ${screenshotHash} != ${repeatedHash}`,
    );
  }

  const rendererViewport = await runtime.page.evaluate(() => ({
    height: innerHeight,
    width: innerWidth,
  }));
  expect(rendererViewport.width).toBeGreaterThan(0);
  expect(rendererViewport.height).toBeGreaterThan(0);
  return {
    effectiveTheme,
    screenshot: relativeScreenshot,
    sha256: screenshotHash,
    state,
    theme,
    url: runtime.page.url,
    viewport: rendererViewport,
    window,
  };
}

async function writeWindowEvidence(
  theme: Theme,
  evidence: Record<string, unknown>,
  events: readonly RuntimeEvent[],
  stderr: readonly string[],
  stdout: readonly string[],
): Promise<void> {
  const directory = path.join(RUNTIME_ROOT, theme);
  await mkdir(directory, { recursive: true });
  await Promise.all([
    writeFile(
      path.join(directory, "runtime.json"),
      `${JSON.stringify(evidence, null, 2)}\n`,
    ),
    writeFile(path.join(directory, "main.stderr.log"), stderr.join("")),
    writeFile(path.join(directory, "main.stdout.log"), stdout.join("")),
    writeFile(
      path.join(directory, "renderer-events.jsonl"),
      events.length > 0
        ? `${events.map((event) => JSON.stringify(event)).join("\n")}\n`
        : "",
    ),
  ]);
}

test.describe("packaged Electron 44 window lifecycle", () => {
  test.describe.configure({ mode: "serial" });

  for (const theme of THEMES) {
    test(`${theme}: normal and maximized product window`, async ({
      browserName: _browserName,
    }, testInfo) => {
      test.setTimeout(240_000);
      const profile = profileDirectory(testInfo, theme);
      const runtimeDirectory = path.join(RUNTIME_ROOT, theme);
      await prepareThemeOutput(profile, runtimeDirectory, theme);
      let runtime: PackagedElectronRuntime | undefined;
      const evidence: Record<string, unknown> = {
        captures: [],
        profileDirectory: path.relative(PHASE_OUTPUT, profile),
        requestedTheme: theme,
      };
      const events: RuntimeEvent[] = [];
      const stderr: string[] = [];
      const stdout: string[] = [];

      try {
        const captures: CaptureRecord[] = [];
        const launches: Record<string, unknown>[] = [];
        for (const state of ["normal", "maximized"] as const) {
          const stateProfile = `${profile}-${state}`;
          await mkdir(stateProfile, { recursive: true });
          await seedMainWindowState(stateProfile, state);
          console.log("Launching packaged window", theme, state);
          runtime = await launchPackagedElectron(stateProfile, {
            windowLifecycle: true,
          });
          await assertPackagedElectronClassification(runtime);
          const effectiveTheme = await setTheme(runtime.page, theme);
          launches.push({
            main: runtime.main,
            renderer: runtime.renderer,
            shell: runtime.shell,
            state,
          });
          console.log("Checking compositor", theme, state);
          captures.push(
            await captureWindow(runtime, theme, effectiveTheme, state),
          );
          console.log("Checking tab strip", theme, state);
          await assertPlatformChrome(runtime.page, process.platform);
          const switchedTab = await exerciseTabStrip(runtime);
          await assertPlatformChrome(switchedTab, process.platform);
          events.push(...runtime.events);
          stderr.push(...runtime.stderr);
          stdout.push(...runtime.stdout);
          await closeElectron(runtime);
          runtime = undefined;
        }
        evidence.captures = captures;
        evidence.launches = launches;
        const classified = classifyRuntimeEvents(events);
        evidence.expectedOffline = classified.expectedOffline;
        evidence.expectedBrandingAborts =
          classified.unexpected.filter(isInitialLogoAbort);
        const unexpected = classified.unexpected.filter(
          (event) => !isInitialLogoAbort(event),
        );
        evidence.unexpected = unexpected;
        expect(
          unexpected,
          "packaged Electron window emitted unexpected renderer errors",
        ).toEqual([]);
      } finally {
        if (runtime) await closeElectron(runtime);
        await writeWindowEvidence(theme, evidence, events, stderr, stdout);
        await Promise.all([
          removeDirectory(profile),
          removeDirectory(`${profile}-normal`),
          removeDirectory(`${profile}-maximized`),
        ]);
      }
    });
  }
});

test.describe("packaged Linux updater lifecycle", () => {
  test("downloads and verifies the selected DEB update", async () => {
    expect(process.platform).toBe("linux");
    expect(process.arch).toBe("x64");

    const profile = path.join(PROFILE_ROOT, "linux-updater");
    const fixture = await startLinuxUpdateFeedServer();
    await removeDirectory(profile);
    await mkdir(profile, { recursive: true });

    const previousArguments = process.env.MYOXUS_ELECTRON_LAUNCH_ARGUMENTS;
    const previousCache = process.env.XDG_CACHE_HOME;
    const launchArguments = previousArguments
      ? (JSON.parse(previousArguments) as string[])
      : [];
    process.env.MYOXUS_ELECTRON_LAUNCH_ARGUMENTS = JSON.stringify([
      ...launchArguments,
      `--ignore-certificate-errors-spki-list=${fixture.certificateSpkiSha256}`,
    ]);
    process.env.XDG_CACHE_HOME = path.join(profile, "cache");

    let runtime: PackagedElectronRuntime | undefined;
    try {
      runtime = await launchPackagedElectron(profile);
      await assertPackagedElectronClassification(runtime);
      const packageType = (
        await readFile(
          path.join(runtime.main.packageResourcesPath, "package-type"),
          "utf8",
        )
      ).trim();
      const result = await runtime.page.evaluate(async (expectedVersion) => {
        type UpdateMeta = { allowAutoUpdate: boolean; version: string };
        type UpdaterApi = {
          checkForUpdates: () => Promise<{ version: string } | null>;
          downloadUpdate: () => Promise<void>;
          setConfig: (config: {
            autoCheckUpdate: boolean;
            autoDownloadUpdate: boolean;
          }) => Promise<void>;
        };
        type UpdaterEvents = {
          onDownloadProgress: (
            callback: (progress: number) => void,
          ) => () => void;
          onUpdateAvailable: (
            callback: (meta: UpdateMeta) => void,
          ) => () => void;
          onUpdateReady: (callback: (meta: UpdateMeta) => void) => () => void;
        };
        const desktopWindow = window as Window & {
          __apis?: { updater?: UpdaterApi };
          __events?: { updater?: UpdaterEvents };
        };
        const api = desktopWindow.__apis?.updater;
        const events = desktopWindow.__events?.updater;
        if (!api || !events) {
          throw new Error("Desktop updater IPC is unavailable");
        }

        const progress: number[] = [];
        const available: UpdateMeta[] = [];
        const ready: UpdateMeta[] = [];
        const unsubscribe = [
          events.onDownloadProgress((value) => progress.push(value)),
          events.onUpdateAvailable((value) => available.push(value)),
          events.onUpdateReady((value) => ready.push(value)),
        ];
        try {
          await api.setConfig({
            autoCheckUpdate: false,
            autoDownloadUpdate: false,
          });
          const checked = await api.checkForUpdates();
          await api.downloadUpdate();
          const deadline = Date.now() + 15_000;
          while (ready.length === 0 && Date.now() < deadline) {
            await new Promise((resolve) => setTimeout(resolve, 50));
          }
          return { available, checked, progress, ready, expectedVersion };
        } finally {
          unsubscribe.forEach((dispose) => dispose());
        }
      }, fixture.version);

      const serverEvidence = fixture.evidence();
      await mkdir(RUNTIME_ROOT, { recursive: true });
      await writeFile(
        path.join(RUNTIME_ROOT, "linux-updater.json"),
        `${JSON.stringify(
          {
            artifactName: fixture.artifactName,
            packageType,
            renderer: result,
            runtime: runtime.main,
            server: serverEvidence,
          },
          null,
          2,
        )}\n`,
      );
      expect(packageType).toBe("deb");
      expect(result.checked).toEqual({ version: fixture.version });
      expect(result.available.at(-1)).toEqual({
        allowAutoUpdate: true,
        version: fixture.version,
      });
      expect(result.progress[0]).toBe(0);
      expect(result.progress.some((value) => value > 0 && value < 100)).toBe(
        true,
      );
      expect(result.progress.at(-1)).toBeCloseTo(100, 3);
      expect(result.ready.at(-1)).toEqual({
        allowAutoUpdate: true,
        version: fixture.version,
      });
      expect(serverEvidence).toMatchObject({
        artifactRequests: 1,
        manifestRequests: 1,
        releaseRequests: 1,
      });
      expect(serverEvidence.bytesServed).toBe(fixture.artifactSize);
      expect(classifyRuntimeEvents(runtime.events).unexpected).toEqual([]);
    } finally {
      if (runtime) await closeElectron(runtime);
      await fixture.close();
      if (previousArguments === undefined) {
        delete process.env.MYOXUS_ELECTRON_LAUNCH_ARGUMENTS;
      } else {
        process.env.MYOXUS_ELECTRON_LAUNCH_ARGUMENTS = previousArguments;
      }
      if (previousCache === undefined) {
        delete process.env.XDG_CACHE_HOME;
      } else {
        process.env.XDG_CACHE_HOME = previousCache;
      }
      await removeDirectory(profile);
    }
  });
});
