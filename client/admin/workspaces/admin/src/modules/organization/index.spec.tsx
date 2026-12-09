// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, test, vi } from "vitest";

const orgQueryMock = vi.hoisted(() => ({
  value: {
    organization: null as { name: string; slug: string } | null,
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

vi.mock("./api", () => ({
  useOrganizationQuery: () => orgQueryMock.value,
}));

vi.mock("./overview-tab", () => ({
  OverviewTab: () => <div data-testid="mock-overview-tab" />,
}));
vi.mock("./units-tab", () => ({
  UnitsTab: () => null,
}));
vi.mock("./unit-types-tab", () => ({
  UnitTypesTab: () => null,
}));
vi.mock("./organigram-tab", () => ({
  OrganigramTab: () => null,
}));
vi.mock("./members-tab", () => ({
  MembersTab: () => null,
}));
vi.mock("./policy-tab", () => ({
  PolicyTab: () => null,
}));
vi.mock("./project-requests-tab", () => ({
  ProjectRequestsTab: () => null,
}));
vi.mock("./import-export-tab", () => ({
  ImportExportTab: () => null,
}));

import { OrganizationPage } from "./index";

describe("OrganizationPage header MetricStack", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  test("renders organization name and slug summary and shows em-dashes while loading or errored", () => {
    orgQueryMock.value = {
      organization: { name: "Acme Corp", slug: "acme-corp" },
      isLoading: false,
      error: undefined,
    };

    const { rerender } = render(
      <MyoxusUIProvider>
        <MemoryRouter>
          <OrganizationPage />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    const summary = screen.getByTestId("organization-status-summary");
    expect(summary.textContent).toContain("Acme Corp");
    expect(summary.textContent).toContain("acme-corp");

    orgQueryMock.value = {
      organization: { name: "Acme Corp", slug: "acme-corp" },
      isLoading: true,
      error: undefined,
    };
    rerender(
      <MyoxusUIProvider>
        <MemoryRouter>
          <OrganizationPage />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByTestId("organization-status-summary").textContent,
    ).not.toContain("Acme Corp");

    orgQueryMock.value = {
      organization: null,
      isLoading: false,
      error: new Error("load failed"),
    };
    rerender(
      <MyoxusUIProvider>
        <MemoryRouter>
          <OrganizationPage />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByTestId("organization-status-summary").textContent,
    ).toContain("—");
  });
});
