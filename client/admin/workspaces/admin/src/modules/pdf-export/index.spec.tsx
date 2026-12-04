import type { ReactElement } from "react";
/** @vitest-environment happy-dom */

import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import enJson from "../../../../../../libs/i18n/src/resources/en.json";

const en: Record<string, string> = enJson;
const tMock = vi.fn((key: string, options?: Record<string, unknown>) => {
  let text = en[key] ?? key;
  if (options) {
    for (const [k, v] of Object.entries(options)) {
      text = text.replace(new RegExp(`\\{\\{${k}\\}\\}`, "g"), String(v));
    }
  }
  return text;
});

const usePdfTemplatesQueryMock = vi.fn();
const usePdfIccProfilesQueryMock = vi.fn();
const useAdminPdfExportJobsQueryMock = vi.fn();

vi.mock("./api", () => ({
  usePdfTemplatesQuery: (...args: unknown[]) =>
    usePdfTemplatesQueryMock(...args),
  usePdfIccProfilesQuery: (...args: unknown[]) =>
    usePdfIccProfilesQueryMock(...args),
  useAdminPdfExportJobsQuery: (...args: unknown[]) =>
    useAdminPdfExportJobsQueryMock(...args),
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () => ({
    t: tMock,
    exists: (key: string) => key in en,
    language: "en",
    changeLanguage: () => Promise.resolve(),
  }),
}));

vi.mock("./components/templates-tab", () => ({
  TemplatesTab: () => <div data-testid="templates-tab">Templates</div>,
}));

vi.mock("./components/workspaces-tab", () => ({
  WorkspacesTab: () => <div data-testid="workspaces-tab">Workspaces</div>,
}));

vi.mock("./components/brand-assets-tab", () => ({
  BrandAssetsTab: () => <div data-testid="brand-tab">Brand</div>,
}));

vi.mock("./components/icc-profiles-tab", () => ({
  IccProfilesTab: () => <div data-testid="icc-tab">ICC</div>,
}));

vi.mock("./components/jobs-tab", () => ({
  JobsTab: () => <div data-testid="jobs-tab">Jobs</div>,
}));

vi.mock("./components/settings-tab", () => ({
  SettingsTab: () => <div data-testid="settings-tab">Settings</div>,
}));

import { PdfExportPage } from "./index";

function renderWithFacade(ui: ReactElement) {
  return render(<MyoxusUIProvider>{ui}</MyoxusUIProvider>);
}

describe("PdfExportPage", () => {
  beforeEach(() => {
    window.history.replaceState({}, "", "/adminfrontend/pdf-export");
    tMock.mockClear();
    usePdfTemplatesQueryMock.mockReset().mockReturnValue({
      templates: [{ id: "tpl-1" }, { id: "tpl-2" }],
      isLoading: false,
      error: undefined,
    });
    usePdfIccProfilesQueryMock.mockReset().mockReturnValue({
      profiles: [{ id: "icc-1" }],
      isLoading: false,
      error: undefined,
    });
    useAdminPdfExportJobsQueryMock.mockReset().mockReturnValue({
      jobs: [
        { id: "job-1", status: "done" },
        { id: "job-2", status: "done" },
      ],
      isLoading: false,
      error: undefined,
    });
  });

  afterEach(() => {
    cleanup();
  });

  test("Templates tab is active by default, keeps status summary mounted across all 6 tabs, and disables background job polling", () => {
    renderWithFacade(<PdfExportPage />);
    expect(usePdfTemplatesQueryMock).toHaveBeenCalledWith(false);
    expect(usePdfIccProfilesQueryMock).toHaveBeenCalled();
    expect(useAdminPdfExportJobsQueryMock).toHaveBeenCalledWith(
      { limit: 100 },
      { refreshInterval: 0 },
    );

    const tabs = screen.getAllByRole("tab");
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");
    expect(screen.getByTestId("templates-tab")).toBeTruthy();

    for (const tab of tabs) {
      fireEvent.click(tab);
      expect(tab.getAttribute("aria-selected")).toBe("true");
      expect(screen.getByTestId("header").textContent).toBe(
        en["admin.pdf-export.title"],
      );
      const summary = screen.getByTestId("pdf-export-status-summary");
      expect(summary.textContent).toContain("2");
      expect(summary.textContent).toContain("1");
      expect(summary.textContent).toContain("2 recent");
    }
  });

  test("prioritizes failed and active render jobs and renders em-dash while loading or on query error", () => {
    useAdminPdfExportJobsQueryMock.mockReturnValue({
      jobs: [
        { id: "job-1", status: "running" },
        { id: "job-2", status: "failed" },
      ],
      isLoading: false,
      error: undefined,
    });
    renderWithFacade(<PdfExportPage />);
    expect(
      screen.getByTestId("pdf-export-status-summary").textContent,
    ).toContain("1 failed");

    cleanup();
    useAdminPdfExportJobsQueryMock.mockReturnValue({
      jobs: [{ id: "job-1", status: "queued" }],
      isLoading: false,
      error: undefined,
    });
    renderWithFacade(<PdfExportPage />);
    expect(
      screen.getByTestId("pdf-export-status-summary").textContent,
    ).toContain("1 running");

    cleanup();
    usePdfTemplatesQueryMock.mockReturnValue({
      templates: [],
      isLoading: true,
      error: undefined,
    });
    usePdfIccProfilesQueryMock.mockReturnValue({
      profiles: [],
      isLoading: false,
      error: new Error("failed"),
    });
    useAdminPdfExportJobsQueryMock.mockReturnValue({
      jobs: [],
      isLoading: true,
      error: undefined,
    });
    renderWithFacade(<PdfExportPage />);
    const fallbackSummary = screen.getByTestId("pdf-export-status-summary");
    expect(fallbackSummary.textContent).not.toContain("0");
    expect(fallbackSummary.textContent).toContain("—");
  });
});
