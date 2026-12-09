// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, test, vi } from "vitest";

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

vi.mock("./catalog-tab", () => ({
  CatalogTab: () => <div data-testid="mock-catalog-tab" />,
}));
vi.mock("./default-policies-tab", () => ({
  DefaultPoliciesTab: () => null,
}));
vi.mock("./import-tab", () => ({
  ImportTab: () => null,
}));
vi.mock("./versions-tab", () => ({
  VersionsTab: () => null,
}));
vi.mock("./assignments-tab", () => ({
  AssignmentsTab: () => null,
}));
vi.mock("./jobs-tab", () => ({
  JobsTab: () => null,
}));
vi.mock("./archive-tab", () => ({
  ArchiveTab: () => null,
}));
vi.mock("./settings-tab", () => ({
  SettingsTab: () => null,
}));

import { TemplatesPage } from "./index";

describe("TemplatesPage header MetricStack", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  test("renders localized registry, reconcile mode, and drift scan summary and hides values while loading or errored", () => {
    appConfigMock.value = {
      ...appConfigMock.value,
      isLoading: false,
      schemaError: null,
      valuesError: null,
      appConfig: {
        template_registry: {
          enabled: true,
          reconcile_default_mode: "managed_until_local_edit",
          drift_scan_enabled: false,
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
    expect(summary.textContent).toContain("admin.common.active");
    expect(summary.textContent).toContain("admin.templates.badge.managed");
    expect(summary.textContent).not.toContain("managed_until_local_edit");
    expect(summary.textContent).toContain("admin.common.disabled");

    appConfigMock.value = {
      ...appConfigMock.value,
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
});
