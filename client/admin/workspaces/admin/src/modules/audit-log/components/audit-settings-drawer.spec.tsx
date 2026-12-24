// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { AuditSettingsDrawer } from "./audit-settings-drawer";

const updateConfigMock = vi.hoisted(() => vi.fn());
const revalidateMock = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));
const swrMutateMock = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));

let configFieldsFixture: Array<{
  path: string;
  value: unknown;
}> = [];

vi.mock("swr", () => ({
  mutate: swrMutateMock,
}));

vi.mock("@myoxus/i18n", () => {
  const proxy = new Proxy(
    {},
    {
      get: (_target, key) => {
        if (key === "language") return "en";
        if (key === "t") {
          return (k: string, vars?: Record<string, string>) =>
            vars ? `${k}:${JSON.stringify(vars)}` : k;
        }
        return () => String(key);
      },
    },
  );
  return {
    I18n: proxy,
    useI18n: () => proxy,
  };
});

vi.mock("../../../use-query", () => ({
  ADMIN_GRAPHQL_CACHE_NAMESPACE: "admin-graphql",
  useQuery: (opts: unknown) =>
    opts
      ? {
          data: {
            admin: {
              adminConfigValues: {
                modules: [
                  {
                    groups: [
                      {
                        fields: configFieldsFixture,
                      },
                    ],
                  },
                ],
              },
            },
          },
          error: null,
          isLoading: false,
          mutate: revalidateMock,
        }
      : {
          data: undefined,
          error: null,
          isLoading: false,
          mutate: revalidateMock,
        },
}));

vi.mock("../../../use-mutation", () => ({
  useMutation: () => ({ trigger: updateConfigMock, isMutating: false }),
}));

describe("AuditSettingsDrawer", () => {
  beforeEach(() => {
    updateConfigMock.mockReset();
    revalidateMock.mockClear();
    swrMutateMock.mockClear();
    configFieldsFixture = [
      { path: "cleanup.audit_retention_days", value: 0 },
      { path: "audit.siem.enabled", value: false },
      { path: "audit.siem.endpoint", value: "" },
      { path: "audit.siem.timeout_seconds", value: 10 },
      {
        path: "audit.siem.secret",
        value: "***REDACTED***",
      },
    ];
  });

  afterEach(() => {
    cleanup();
  });

  test("preserves masked SIEM secret without rendering or resubmitting sentinel and supports explicit clear", async () => {
    updateConfigMock.mockResolvedValue({
      admin: {
        adminUpdateConfig: {
          applied: true,
          fieldErrors: [],
        },
      },
    });

    render(
      <MyoxusUIProvider>
        <AuditSettingsDrawer open onClose={() => undefined} />
      </MyoxusUIProvider>,
    );

    // Masked secret must NEVER be rendered into the input field
    const secretInput = (await screen.findByTestId(
      "audit-siem-secret-input",
    )) as HTMLInputElement;
    expect(secretInput.value).toBe("");
    expect(screen.getByTestId("audit-siem-secret-badge").textContent).toBe(
      "admin.audit-log.settings.siem-secret-configured",
    );

    // Update retention days & SIEM endpoint without touching secret -> secret omitted from payload
    fireEvent.change(screen.getByTestId("audit-retention-days-input"), {
      target: { value: "90" },
    });
    fireEvent.change(screen.getByTestId("audit-siem-endpoint-input"), {
      target: { value: "https://siem.example.com/ingest" },
    });
    fireEvent.click(screen.getByTestId("audit-settings-save-button"));

    await waitFor(() =>
      expect(updateConfigMock).toHaveBeenCalledWith({
        updates: [
          { module: "cleanup", key: "audit_retention_days", value: 90 },
          {
            module: "audit",
            key: "siem.endpoint",
            value: "https://siem.example.com/ingest",
          },
        ],
      }),
    );

    // Explicit clear sends empty string for audit.siem.secret
    updateConfigMock.mockClear();
    fireEvent.click(screen.getByTestId("audit-siem-secret-clear-toggle"));
    fireEvent.click(screen.getByTestId("audit-settings-save-button"));
    await waitFor(() =>
      expect(updateConfigMock).toHaveBeenCalledWith({
        updates: expect.arrayContaining([
          { module: "audit", key: "siem.secret", value: "" },
        ]),
      }),
    );
  });
});
