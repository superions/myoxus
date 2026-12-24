// SPDX-License-Identifier: AGPL-3.0-or-later

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getMainWindow: vi.fn(),
  quitAfterAdmission: vi.fn(async () => true),
}));

vi.mock("electron", () => ({
  app: { quit: vi.fn(), relaunch: vi.fn() },
  nativeImage: { createFromBuffer: vi.fn() },
  nativeTheme: { themeSource: "system" },
  Notification: { isSupported: () => false },
}));
vi.mock("../../src/main/clipboard", () => ({ writePngToClipboard: vi.fn() }));
vi.mock("../../src/main/close-admission", () => ({
  rendererCloseAdmission: {
    answer: vi.fn(),
    register: vi.fn(),
    unregister: vi.fn(),
  },
}));
vi.mock("../../src/main/cleanup", () => ({
  quitAfterAdmission: mocks.quitAfterAdmission,
}));
vi.mock("../../src/main/security/open-external", () => ({
  openExternalSafely: vi.fn(),
}));
vi.mock("../../src/main/shared-storage/storage", () => ({
  globalStateStorage: {
    get: vi.fn(() => ({})),
    watch: vi.fn(() => ({ pipe: vi.fn() })),
  },
}));
vi.mock("../../src/main/windows-manager", () => ({
  WebContentViewsManager: { instance: {} },
  MainWindowManager: { instance: {} },
  activateView: vi.fn(),
  addTab: vi.fn(),
  closeTab: vi.fn(),
  ensureTabLoaded: vi.fn(),
  getMainWindow: mocks.getMainWindow,
  getOnboardingWindow: vi.fn(),
  getTabViewsMeta: vi.fn(),
  getTabsStatus: vi.fn(),
  getWorkbenchMeta: vi.fn(),
  handleWebContentsResize: vi.fn(),
  isActiveTab: vi.fn(),
  markOnboardingReady: vi.fn(),
  moveTab: vi.fn(),
  pingAppLayoutReady: vi.fn(),
  showDevTools: vi.fn(),
  showTab: vi.fn(),
  updateActiveViewMeta: vi.fn(),
  updateWorkbenchMeta: vi.fn(),
  updateWorkbenchViewMeta: vi.fn(),
}));
vi.mock("../../src/main/windows-manager/context-menu", () => ({
  showTabContextMenu: vi.fn(),
}));
vi.mock("../../src/main/windows-manager/onboarding-state", () => ({
  completeOnboarding: vi.fn(),
}));
vi.mock("../../src/main/ui/bookmark-data", () => ({
  getBookmarkDataByLink: vi.fn(),
}));
vi.mock("../../src/main/ui/challenge", () => ({
  getChallengeResponse: vi.fn(),
}));
vi.mock("../../src/main/ui/save-pdf", () => ({ savePdf: vi.fn() }));
vi.mock("../../src/main/ui/save-file-export", () => ({
  saveExportFile: vi.fn(),
}));

describe("uiHandlers.handleCloseApp", () => {
  beforeEach(() => {
    vi.resetModules();
    mocks.getMainWindow.mockReset();
    mocks.quitAfterAdmission.mockClear();
  });

  afterEach(() => {
    vi.resetModules();
  });

  test("delegates to mainWindow.close() when the main window is alive", async () => {
    const close = vi.fn();
    mocks.getMainWindow.mockResolvedValue({ close, isDestroyed: () => false });
    const { uiHandlers } = await import("../../src/main/ui/handlers");

    await uiHandlers.handleCloseApp();

    expect(close).toHaveBeenCalledTimes(1);
    expect(mocks.quitAfterAdmission).not.toHaveBeenCalled();
  });

  test("falls back to quitAfterAdmission() when the main window is already destroyed", async () => {
    const close = vi.fn();
    mocks.getMainWindow.mockResolvedValue({ close, isDestroyed: () => true });
    const { uiHandlers } = await import("../../src/main/ui/handlers");

    await uiHandlers.handleCloseApp();

    expect(close).not.toHaveBeenCalled();
    expect(mocks.quitAfterAdmission).toHaveBeenCalledTimes(1);
  });

  test("falls back to quitAfterAdmission() when no live main window exists", async () => {
    mocks.getMainWindow.mockResolvedValue(undefined);
    const { uiHandlers } = await import("../../src/main/ui/handlers");

    await uiHandlers.handleCloseApp();

    expect(mocks.quitAfterAdmission).toHaveBeenCalledTimes(1);
  });
});
