// SPDX-License-Identifier: AGPL-3.0-or-later

import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";

import type {
  ClientHandler,
  UpdateInfo,
  UpdaterState,
} from "@myoxus/desktop-api-contract";
import { expect, test } from "@playwright/test";
import {
  _electron as electron,
  type ElectronApplication,
  type Page,
} from "playwright";

import { startRealUpdateFeedServer } from "../fixtures/update-feed-server";

type Backend = "deb" | "flatpak" | "homebrew" | "nsis" | "rpm" | "zip";
type Phase =
  | "external-after"
  | "external-before"
  | "external-adopted"
  | "update"
  | "verify";

const required = (name: string): string => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const backend = required("MYOXUS_UPDATE_E2E_BACKEND") as Backend;
const phase = required("MYOXUS_UPDATE_E2E_PHASE") as Phase;
const executablePath = required("MYOXUS_UPDATE_E2E_EXECUTABLE");
const channel = required("MYOXUS_UPDATE_E2E_CHANNEL") as
  "beta" | "internal" | "stable";
const sourceVersion = required("MYOXUS_UPDATE_E2E_SOURCE_VERSION");
const targetVersion = required("MYOXUS_UPDATE_E2E_TARGET_VERSION");
const profile = required("MYOXUS_UPDATE_E2E_PROFILE");
const evidenceDirectory = required("MYOXUS_UPDATE_E2E_EVIDENCE");
const artifactPath = process.env.MYOXUS_UPDATE_E2E_ARTIFACT?.trim();
const feedPort = Number(process.env.MYOXUS_UPDATE_E2E_FEED_PORT);
const expectedFlatpakId = {
  beta: "org.myoxus.beta",
  internal: "org.myoxus.internal",
  stable: "org.myoxus.desktop",
}[channel];

if (
  !["deb", "flatpak", "homebrew", "nsis", "rpm", "zip"].includes(backend) ||
  ![
    "external-after",
    "external-before",
    "external-adopted",
    "update",
    "verify",
  ].includes(phase) ||
  !["beta", "internal", "stable"].includes(channel)
) {
  throw new Error("Invalid Electron update E2E environment contract");
}

type UpdateApi = {
  checkForUpdates: () => Promise<UpdateInfo>;
  getState: () => Promise<UpdaterState>;
  currentVersion: () => Promise<string>;
  downloadLifecycle: (expectedVersion: string) => Promise<{
    available: { allowAutoUpdate: boolean; version: string }[];
    checked: UpdateInfo;
    progress: number[];
    ready: { allowAutoUpdate: boolean; version: string }[];
  }>;
  quitAndInstall: () => Promise<void>;
};

async function launch(
  certificateSpkiSha256?: string,
): Promise<{ app: ElectronApplication; api: UpdateApi; page: Page }> {
  const environment = Object.fromEntries(
    Object.entries(process.env).filter(
      (entry): entry is [string, string] => entry[1] !== undefined,
    ),
  );
  delete environment.ELECTRON_E2E;
  delete environment.ELECTRON_E2E_PACKAGE_TYPE;
  delete environment.ELECTRON_E2E_UPDATE_FEED;
  // The CI workflow may build several channels under a stable host default.
  // Exercise the packaged channel and explicit fixture profile, not that default.
  delete environment.BUILD_TYPE;
  environment.NODE_ENV = "production";
  const app = await electron.launch({
    chromiumSandbox: process.platform === "linux",
    args: [
      `--user-data-dir=${profile}`,
      "--no-first-run",
      ...(certificateSpkiSha256
        ? [`--ignore-certificate-errors-spki-list=${certificateSpkiSha256}`]
        : []),
    ],
    // A Windows process inherits an open handle to its working directory.
    // Keep that handle outside the tree the portable owner will exchange.
    cwd:
      backend === "zip" ? path.dirname(profile) : path.dirname(executablePath),
    env: environment,
    executablePath,
    locale: "en-US",
    timeout: 60_000,
  });
  // Keep Main/updater failures visible even if activation never reaches the
  // final evidence write. This process uses only the task-owned fixture profile.
  for (const output of [app.process().stdout, app.process().stderr]) {
    output?.on("data", (chunk) =>
      process.stdout.write(`[electron ${backend}/${phase}] ${chunk}`),
    );
  }
  const page = await openWorkbench(app).catch(async (error) => {
    await app.close();
    throw error;
  });
  return {
    app,
    page,
    api: {
      checkForUpdates: () =>
        page.evaluate(() =>
          (
            globalThis as typeof globalThis & {
              __apis: { updater: UpdateApi };
            }
          ).__apis.updater.checkForUpdates(),
        ),
      getState: () =>
        page.evaluate(() =>
          (
            globalThis as typeof globalThis & { __apis: { updater: UpdateApi } }
          ).__apis.updater.getState(),
        ),
      currentVersion: () =>
        page.evaluate(() =>
          (
            globalThis as typeof globalThis & {
              __apis: { updater: UpdateApi };
            }
          ).__apis.updater.currentVersion(),
        ),
      downloadLifecycle: (expectedVersion) =>
        page.evaluate(async (targetVersion) => {
          type UpdateMeta = { allowAutoUpdate: boolean; version: string };
          type RuntimeUpdaterApi = {
            checkForUpdates: () => Promise<UpdateInfo>;
            downloadUpdate: () => Promise<void>;
            setConfig: (config: {
              autoCheckUpdate: boolean;
              autoDownloadUpdate: boolean;
            }) => Promise<void>;
          };
          type RuntimeUpdaterEvents = {
            onDownloadProgress: (
              callback: (progress: number | null) => void,
            ) => () => void;
            onUpdateAvailable: (
              callback: (meta: UpdateMeta | null) => void,
            ) => () => void;
            onUpdateReady: (
              callback: (meta: UpdateMeta | null) => void,
            ) => () => void;
          };
          const desktopWindow = globalThis as typeof globalThis & {
            __apis: { updater: RuntimeUpdaterApi };
            __events?: { updater?: RuntimeUpdaterEvents };
          };
          const events = desktopWindow.__events?.updater;
          if (!events)
            throw new Error("Packaged updater events are unavailable");
          const progress: number[] = [];
          const available: UpdateMeta[] = [];
          const ready: UpdateMeta[] = [];
          const dispose = [
            events.onDownloadProgress((value) => {
              if (value !== null) progress.push(value);
            }),
            events.onUpdateAvailable((value) => {
              if (value) available.push(value);
            }),
            events.onUpdateReady((value) => {
              if (value) ready.push(value);
            }),
          ];
          try {
            await desktopWindow.__apis.updater.setConfig({
              autoCheckUpdate: false,
              autoDownloadUpdate: false,
            });
            const checked =
              await desktopWindow.__apis.updater.checkForUpdates();
            await desktopWindow.__apis.updater.downloadUpdate();
            const deadline = Date.now() + 30_000;
            while (
              ready.at(-1)?.version !== targetVersion &&
              Date.now() < deadline
            ) {
              await new Promise((resolve) => setTimeout(resolve, 50));
            }
            return { available, checked, progress, ready };
          } finally {
            dispose.forEach((unsubscribe) => unsubscribe());
          }
        }, expectedVersion),
      quitAndInstall: () =>
        page.evaluate(() => {
          void (
            globalThis as typeof globalThis & {
              __apis: { updater: UpdateApi };
            }
          ).__apis.updater.quitAndInstall();
        }),
    },
  };
}

async function openWorkbench(app: ElectronApplication): Promise<Page> {
  const first = await app.firstWindow({ timeout: 60_000 });
  await first.waitForURL("assets://./onboarding");
  // firstWindow resolves while onboarding can still be loading. Main shows
  // the window after the layout handshake, so teardown must wait for it.
  await expect
    .poll(
      () =>
        app.evaluate(({ BrowserWindow }) =>
          BrowserWindow.getAllWindows().some(
            (window) =>
              window.isVisible() && !window.webContents.isLoadingMainFrame(),
          ),
        ),
      { timeout: 30_000 },
    )
    .toBe(true);
  // Check the unfinished tour before opening the workbench, the only
  // renderer that receives the helper MessagePort for native SQLite.
  if (phase !== "update" && phase !== "external-before") {
    expect(
      await first.evaluate(async () => {
        const { sharedStorage } = (
          window as unknown as { __apis: ClientHandler }
        ).__apis;
        return (await sharedStorage.getAllGlobalState()).onboardingState;
      }),
    ).toEqual({ completed: false });
  }
  const closed = first.waitForEvent("close", { timeout: 30_000 });
  await first.evaluate(() => {
    void (
      window as unknown as { __apis: ClientHandler }
    ).__apis.ui.handleOpenMainApp();
  });
  await closed;
  // The shell and app are separate WebContentsViews in one window.
  async function workbench() {
    for (const candidate of app.context().pages()) {
      if (!candidate.url().startsWith("assets://./")) continue;
      const ready = await candidate
        .evaluate(() => {
          const desktop = window as unknown as {
            __appInfo?: { viewId?: string; windowName?: string };
            __apis?: ClientHandler;
          };
          return (
            desktop.__appInfo?.windowName === "main" &&
            desktop.__appInfo.viewId?.startsWith("app-") &&
            !!desktop.__apis?.updater &&
            !!desktop.__apis.store
          );
        })
        .catch(() => false);
      if (ready) return candidate;
    }
    return undefined;
  }
  let page: Page | undefined;
  await expect
    .poll(
      async () => {
        page = await workbench();
        return !!page;
      },
      { timeout: 30_000 },
    )
    .toBe(true);
  if (!page) throw new Error("Packaged Electron workbench IPC is unavailable");
  if (
    phase === "update" ||
    phase === "external-before" ||
    phase === "external-adopted"
  ) {
    // Keep this synthetic profile on the onboarding startup path across
    // the real replacement. The regular runtime smoke covers completed tours.
    await page.evaluate(async () =>
      (
        window as unknown as { __apis: ClientHandler }
      ).__apis.sharedStorage.setGlobalState(
        "onboardingState",
        { completed: false },
        "update-lifecycle",
      ),
    );
  }
  return page;
}

async function writeEvidence(value: unknown): Promise<void> {
  await mkdir(evidenceDirectory, { recursive: true });
  await writeFile(
    path.join(evidenceDirectory, `${channel}-${backend}-${phase}.json`),
    `${JSON.stringify(value, null, 2)}\n`,
  );
}

async function assertRetainedProfile(
  app: ElectronApplication,
  page: Page,
  initialize = false,
) {
  const marker = `${channel}:${sourceVersion}->${targetVersion}`;
  // The installation guests carry only Playwright. This is the encoded Yjs
  // update for text "content" = "N+1" (client 17), read back byte-for-byte.
  const update = [
    1, 1, 17, 0, 4, 1, 7, 99, 111, 110, 116, 101, 110, 116, 3, 78, 43, 49, 0,
  ];
  const workspaceId = createHash("sha256")
    .update(profile)
    .digest("hex")
    .slice(0, 32);
  const actual = await page.evaluate(
    async ({ marker, initialize, update, workspaceId }) => {
      const { sharedStorage, store } = (
        window as unknown as Window & { __apis: ClientHandler }
      ).__apis;
      const id = `@peer(local);@type(workspace);@id(${workspaceId});`;
      await store.connect(id);
      try {
        if (initialize) {
          await sharedStorage.setGlobalState(
            "updateLifecycleProbe",
            marker,
            "update-lifecycle",
          );
          await sharedStorage.setGlobalState(
            "spellCheckState",
            { enabled: false },
            "update-lifecycle",
          );
          await store.pushUpdate(
            id,
            "update-lifecycle",
            new Uint8Array(update),
          );
        }
        const state = await sharedStorage.getAllGlobalState();
        const updates = await store.getDocUpdates(id, "update-lifecycle");
        return {
          marker: state.updateLifecycleProbe,
          preference: state.spellCheckState,
          updates: updates.map((entry) => Array.from(entry.bin)),
        };
      } finally {
        await store.disconnect(id);
      }
    },
    { marker, initialize, update, workspaceId },
  );
  expect(actual).toEqual({
    marker,
    preference: { enabled: false },
    updates: [update],
  });
  // No real credentials or network. A persistent HTTP-only cookie must survive
  // in the same partition without becoming visible to a second server.
  const cookies = await app.evaluate(
    async ({ session }, { initialize, marker }) => {
      const url = "https://update.example.invalid/";
      const name = "myoxus-update-session";
      const jar = session.fromPartition("persist:myoxus-update-owner").cookies;
      if (initialize) {
        await jar.set({
          url,
          name,
          value: marker,
          secure: true,
          httpOnly: true,
          expirationDate: Math.floor(Date.now() / 1000) + 86400,
        });
        await jar.flushStore();
      }
      const other = session.fromPartition(
        "persist:myoxus-update-other",
      ).cookies;
      return {
        owned: (await jar.get({ url, name })).map((cookie) => cookie.value),
        foreign: (await other.get({ url, name })).length,
      };
    },
    { initialize, marker },
  );
  expect(cookies).toEqual({ owned: [marker], foreign: 0 });
}

test("real two-version desktop update lifecycle", async () => {
  test.setTimeout(120_000);

  if (
    phase === "verify" ||
    phase === "external-after" ||
    phase === "external-adopted"
  ) {
    const { app, api, page } = await launch();
    try {
      const version = await api.currentVersion();
      expect(version).toBe(
        phase === "external-adopted" ? sourceVersion : targetVersion,
      );
      await assertRetainedProfile(app, page);
      if (
        backend === "homebrew" ||
        backend === "zip" ||
        backend === "flatpak"
      ) {
        const reason =
          backend === "homebrew"
            ? "external-macos-install"
            : backend === "zip"
              ? "portable"
              : "externally-managed";
        expect(await api.getState()).toMatchObject({
          availability: { state: "disabled", reason },
        });
        expect(await api.checkForUpdates()).toEqual({
          state: "unavailable",
          reason,
        });
      }
      const flatpak =
        backend === "flatpak" && phase === "external-after"
          ? await app.evaluate(() => {
              const runtimeProcess = (
                globalThis as typeof globalThis & { process: NodeJS.Process }
              ).process;
              const fs = runtimeProcess.getBuiltinModule("node:fs");
              return {
                flatpakId: runtimeProcess.env.FLATPAK_ID ?? null,
                infoExists: fs.existsSync("/.flatpak-info"),
              };
            })
          : null;
      if (flatpak) {
        expect(flatpak).toEqual({
          flatpakId: expectedFlatpakId,
          infoExists: true,
        });
      }
      await writeEvidence({
        backend,
        channel,
        flatpak,
        phase,
        version,
        profileRetained: true,
      });
    } finally {
      await app.close();
    }
    return;
  }

  if (phase === "external-before") {
    const { app, api, page } = await launch();
    try {
      expect(await api.currentVersion()).toBe(sourceVersion);
      await assertRetainedProfile(app, page, true);
      const reason =
        backend === "homebrew"
          ? "external-macos-install"
          : "externally-managed";
      expect(await api.getState()).toMatchObject({
        availability: { state: "disabled", reason },
        progress: null,
      });
      expect(await api.checkForUpdates()).toEqual({
        state: "unavailable",
        reason,
      });
      const flatpak =
        backend === "flatpak"
          ? await app.evaluate(() => {
              const runtimeProcess = (
                globalThis as typeof globalThis & { process: NodeJS.Process }
              ).process;
              const fs = runtimeProcess.getBuiltinModule("node:fs");
              return {
                flatpakId: runtimeProcess.env.FLATPAK_ID ?? null,
                infoExists: fs.existsSync("/.flatpak-info"),
              };
            })
          : null;
      if (flatpak)
        expect(flatpak).toEqual({
          flatpakId: expectedFlatpakId,
          infoExists: true,
        });
      await writeEvidence({
        backend,
        channel,
        flatpak,
        phase,
        updaterState: reason,
        version: sourceVersion,
      });
    } finally {
      await app.close();
    }
    return;
  }

  if (!artifactPath || !Number.isInteger(feedPort) || feedPort < 1024) {
    throw new Error(
      "Update phase requires a real artifact and a non-privileged feed port",
    );
  }
  const fixture = await startRealUpdateFeedServer({
    artifactPath,
    channel,
    port: feedPort,
    version: targetVersion,
  });
  const { app, api, page } = await launch(fixture.certificateSpkiSha256);
  try {
    expect(await api.currentVersion()).toBe(sourceVersion);
    await assertRetainedProfile(app, page, true);

    if (backend === "zip") {
      expect(await api.getState()).toMatchObject({
        availability: { state: "disabled", reason: "portable" },
        progress: null,
      });
      expect(await api.checkForUpdates()).toEqual({
        state: "unavailable",
        reason: "portable",
      });
      const server = fixture.evidence();
      expect(server.releaseRequests).toBe(0);
      expect(server.manifestRequests).toBe(0);
      expect(server.artifactRequests).toBe(0);
      await writeEvidence({
        backend,
        channel,
        phase,
        server,
        updaterState: "portable",
        version: sourceVersion,
      });
      return;
    }

    expect(await api.getState()).toMatchObject({
      availability: { state: "enabled" },
      progress: null,
    });
    const lifecycle = await api.downloadLifecycle(targetVersion);
    expect(lifecycle.checked).toEqual({
      state: "checked",
      version: targetVersion,
    });
    expect(lifecycle.available.at(-1)).toEqual({
      allowAutoUpdate: true,
      version: targetVersion,
    });
    expect(lifecycle.progress.at(0)).toBe(0);
    const progressMode = "percent";
    expect(lifecycle.progress.some((value) => value > 0)).toBe(true);
    expect(lifecycle.progress.at(-1)).toBeCloseTo(100, 3);
    expect(lifecycle.ready.at(-1)).toEqual({
      allowAutoUpdate: true,
      version: targetVersion,
    });
    const server = fixture.evidence();
    expect(server.releaseRequests).toBeGreaterThanOrEqual(1);
    expect(server.manifestRequests).toBeGreaterThanOrEqual(1);
    expect(server.artifactRequests).toBeGreaterThanOrEqual(1);
    expect(server.requestPaths).toContain(
      channel === "stable"
        ? "/repos/superions/myoxus/releases"
        : "/api/v1/repos/myoxus/packages/releases",
    );
    expect(server.bytesServed).toBeGreaterThanOrEqual(fixture.artifactSize);
    const artifactHash = createHash("sha512");
    for await (const chunk of createReadStream(artifactPath))
      artifactHash.update(chunk);
    expect(artifactHash.digest("base64")).toBe(fixture.artifactSha512);

    await writeEvidence({
      artifact: {
        name: fixture.artifactName,
        sha512: fixture.artifactSha512,
        size: fixture.artifactSize,
      },
      backend,
      channel,
      lifecycle,
      phase,
      progressMode,
      server,
      sourceVersion,
      targetVersion,
    });
    const exited = new Promise<void>((resolve, reject) => {
      if (
        app.process().exitCode !== null ||
        app.process().signalCode !== null
      ) {
        resolve();
        return;
      }
      const timeout = setTimeout(
        () => reject(new Error("Electron did not exit for update activation")),
        30_000,
      );
      app.process().once("exit", () => {
        clearTimeout(timeout);
        resolve();
      });
    });
    await Promise.all([
      api.quitAndInstall().catch(async (error) => {
        // Successful activation can close the renderer before the triggering
        // IPC reply arrives. Accept only that specific error after a real exit;
        // the wrapper still verifies installed bytes, version and profile.
        if (
          !(error instanceof Error) ||
          !error.message.includes(
            "Target page, context or browser has been closed",
          )
        )
          throw error;
        await exited;
      }),
      exited,
    ]);
  } finally {
    // Release Playwright's inspector/context even when the updater already
    // exited Main; process exit alone does not dispose the automation owner.
    await app.close();
    await fixture.close();
  }
});
