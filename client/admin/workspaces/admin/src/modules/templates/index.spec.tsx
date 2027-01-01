// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const appConfigMock = vi.hoisted(() => ({
  value: {
    schema: null,
    appConfig: {} as Record<string, unknown>,
    patchedAppConfig: {} as Record<string, unknown>,
    update: vi.fn(),
    saveGroup: vi.fn().mockResolvedValue(undefined),
    resetGroup: vi.fn(),
    isGroupDirty: () => false,
    isGroupSaving: () => false,
    getGroupVersion: () => 0,
    fieldErrorsByPath: {},
    isLoading: false,
    schemaError: null as Error | null,
    valuesError: null as Error | null,
  },
}));

const catalogSummaryMock = vi.hoisted(() => ({
  value: {
    entries: [],
    totalCount: 107,
    isLoading: false,
    error: undefined as Error | undefined,
  },
}));

const pdfSummaryMock = vi.hoisted(() => ({
  value: {
    templates: [
      { id: "pdf-1", deletedAt: null, engineCompatible: true },
      { id: "pdf-2", deletedAt: null, engineCompatible: true },
    ] as Array<{
      id: string;
      deletedAt: string | null;
      engineCompatible?: boolean;
    }>,
    isLoading: false,
    error: undefined as Error | undefined,
  },
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () => ({
    language: "en",
    t: (key: string) => key,
  }),
}));

vi.mock("../settings/use-app-config", () => ({
  useAppConfig: () => appConfigMock.value,
}));

vi.mock("../common", () => ({
  useRevalidateServerConfig: () => vi.fn(),
}));

vi.mock("./api", () => ({
  useTemplateCatalogQuery: () => catalogSummaryMock.value,
}));

vi.mock("../pdf-export/api", () => ({
  usePdfTemplatesQuery: () => pdfSummaryMock.value,
}));

vi.mock("../pdf-export/components/templates-tab", () => ({
  TemplatesTab: () => <div data-testid="mock-pdf-templates-tab" />,
}));
vi.mock("../pdf-export/components/workspaces-tab", () => ({
  WorkspacesTab: () => <div data-testid="mock-pdf-workspaces-tab" />,
}));
vi.mock("./mail-templates-tab", () => ({
  MailTemplatesTab: () => <div data-testid="mock-mail-templates-tab" />,
}));
vi.mock("./html-templates-tab", () => ({
  HtmlTemplatesTab: () => <div data-testid="mock-html-templates-tab" />,
}));
vi.mock("./slot-overrides/api", () => ({
  useTemplateSlotOverridesQuery: () => ({
    slots: [],
    isLoading: false,
    error: undefined,
  }),
}));

vi.mock("./catalog-tab", () => ({
  CatalogTab: () => <div data-testid="mock-catalog-tab" />,
}));
vi.mock("./default-policies-tab", () => ({
  DefaultPoliciesTab: () => <div data-testid="mock-default-policies-tab" />,
}));
vi.mock("./import-tab", () => ({
  ImportTab: () => <div data-testid="mock-import-tab" />,
}));
vi.mock("./versions-tab", () => ({
  VersionsTab: () => <div data-testid="mock-versions-tab" />,
}));
vi.mock("./assignments-tab", () => ({
  AssignmentsTab: () => <div data-testid="mock-assignments-tab" />,
}));
vi.mock("./jobs-tab", () => ({
  JobsTab: () => <div data-testid="mock-jobs-tab" />,
}));
vi.mock("./archive-tab", () => ({
  ArchiveTab: () => <div data-testid="mock-archive-tab" />,
}));
vi.mock("./settings-tab", () => ({
  SettingsTab: () => <div data-testid="mock-settings-tab" />,
}));

import { TemplatesPage } from "./index";

describe("TemplatesPage consolidated 2-level IA and MetricStack", () => {
  beforeEach(() => {
    window.history.replaceState({}, "", "/adminfrontend/templates");
    catalogSummaryMock.value = {
      entries: [],
      totalCount: 107,
      isLoading: false,
      error: undefined,
    };
    pdfSummaryMock.value = {
      templates: [
        { id: "pdf-1", deletedAt: null, engineCompatible: true },
        { id: "pdf-2", deletedAt: null, engineCompatible: true },
      ],
      isLoading: false,
      error: undefined,
    };
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  test("renders concise content templates, PDF templates, and registry summary and hides values while loading or errored", () => {
    appConfigMock.value = {
      ...appConfigMock.value,
      isLoading: false,
      schemaError: null,
      valuesError: null,
      appConfig: {
        template_registry: {
          enabled: true,
        },
      },
    };

    const { rerender } = render(
      <MyoxusUIProvider>
        <MemoryRouter>
          <TemplatesPage />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    const summary = screen.getByTestId("templates-status-summary");
    expect(summary.textContent).toContain("107");
    expect(summary.textContent).toContain("2");
    expect(summary.textContent).toContain("admin.common.active");

    appConfigMock.value = {
      ...appConfigMock.value,
      isLoading: true,
    };
    catalogSummaryMock.value = {
      ...catalogSummaryMock.value,
      isLoading: true,
    };
    pdfSummaryMock.value = {
      ...pdfSummaryMock.value,
      isLoading: true,
    };
    rerender(
      <MyoxusUIProvider>
        <MemoryRouter>
          <TemplatesPage />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByTestId("templates-status-summary").textContent,
    ).not.toContain("admin.common.active");

    appConfigMock.value = {
      ...appConfigMock.value,
      isLoading: false,
      valuesError: new Error("config failed"),
    };
    rerender(
      <MyoxusUIProvider>
        <MemoryRouter>
          <TemplatesPage />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByTestId("templates-status-summary").textContent,
    ).not.toContain("admin.common.active");
  });

  test("switches cleanly between Level-1 content, pdf, mail, html, and settings tabs and Level-2 subtabs", () => {
    render(
      <MyoxusUIProvider>
        <MemoryRouter>
          <TemplatesPage />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    expect(screen.queryByTestId("mock-catalog-tab")).not.toBeNull();

    fireEvent.click(screen.getByTestId("templates-tab-pdf"));
    expect(screen.queryByTestId("mock-pdf-templates-tab")).not.toBeNull();
    expect(window.location.search).toBe("?tab=pdf");

    fireEvent.click(screen.getByTestId("templates-pdf-tab-workspaces"));
    expect(screen.queryByTestId("mock-pdf-workspaces-tab")).not.toBeNull();
    expect(window.location.search).toBe("?tab=pdf&subtab=workspaces");

    fireEvent.click(screen.getByTestId("templates-tab-mail"));
    expect(screen.queryByTestId("mock-mail-templates-tab")).not.toBeNull();
    expect(window.location.search).toBe("?tab=mail");

    fireEvent.click(screen.getByTestId("templates-tab-html"));
    expect(screen.queryByTestId("mock-html-templates-tab")).not.toBeNull();
    expect(window.location.search).toBe("?tab=html");

    fireEvent.click(screen.getByTestId("templates-tab-settings"));
    expect(screen.queryByTestId("mock-settings-tab")).not.toBeNull();
    expect(window.location.search).toBe("?tab=settings");
  });

  test("normalizes legacy top-level content query aliases such as ?tab=import", () => {
    window.history.replaceState({}, "", "/adminfrontend/templates?tab=import");

    render(
      <MyoxusUIProvider>
        <MemoryRouter>
          <TemplatesPage />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    expect(screen.queryByTestId("mock-import-tab")).not.toBeNull();
    expect(window.location.search).toBe("?subtab=import");
  });
});
