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

import type { AppConfig } from "../settings/config";
import { ScimSettingsTab } from "./scim-tab";

const mutateQueryMock = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));
const updateConfigMock = vi.hoisted(() => vi.fn().mockResolvedValue({}));
const createTokenMock = vi.hoisted(() => vi.fn());
const rotateTokenMock = vi.hoisted(() => vi.fn());
const revokeTokenMock = vi.hoisted(() => vi.fn());
const swrMutateMock = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));

let tokenFixture = [
  {
    id: "tok-1",
    label: "Microsoft Entra ID",
    tokenPrefix: "scim_1234567",
    createdBy: "admin-1",
    createdAt: "2026-12-23T12:00:00Z",
    lastUsedAt: null,
    revokedAt: null,
    active: true,
  },
];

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

vi.mock("../../use-query", () => ({
  ADMIN_GRAPHQL_CACHE_NAMESPACE: "admin-graphql",
  useQuery: () => ({
    data: { admin: { scimTokens: tokenFixture } },
    error: null,
    isLoading: false,
    mutate: mutateQueryMock,
  }),
}));

vi.mock("../../use-mutation", () => ({
  useMutation: ({ mutation }: { mutation: { id: string } }) => {
    if (mutation.id.includes("adminCreateScimToken")) {
      return { trigger: createTokenMock, isMutating: false };
    }
    if (mutation.id.includes("adminRotateScimToken")) {
      return { trigger: rotateTokenMock, isMutating: false };
    }
    if (mutation.id.includes("adminRevokeScimToken")) {
      return { trigger: revokeTokenMock, isMutating: false };
    }
    return { trigger: updateConfigMock, isMutating: false };
  },
}));

vi.mock("../common", () => ({
  useRevalidateServerConfig: () => vi.fn().mockResolvedValue(undefined),
}));

describe("ScimSettingsTab", () => {
  beforeEach(() => {
    mutateQueryMock.mockClear();
    updateConfigMock.mockClear();
    createTokenMock.mockReset();
    rotateTokenMock.mockReset();
    revokeTokenMock.mockReset();
    tokenFixture = [
      {
        id: "tok-1",
        label: "Microsoft Entra ID",
        tokenPrefix: "scim_1234567",
        createdBy: "admin-1",
        createdAt: "2026-12-23T12:00:00Z",
        lastUsedAt: null,
        revokedAt: null,
        active: true,
      },
    ];
  });

  afterEach(() => {
    cleanup();
  });

  test("displays endpoint URL, masked token prefix, one-time creation secret, and revocation", async () => {
    createTokenMock.mockResolvedValue({
      admin: {
        createScimToken: {
          plaintextToken: "scim_super_secret_once_token_value",
          token: {
            id: "tok-2",
            label: "Okta Provisioner",
            tokenPrefix: "scim_super_s",
            createdBy: "admin-1",
            createdAt: "2026-12-23T13:00:00Z",
            lastUsedAt: null,
            revokedAt: null,
            active: true,
          },
        },
      },
    });
    revokeTokenMock.mockResolvedValue({
      admin: {
        revokeScimToken: {
          ...tokenFixture[0],
          active: false,
          revokedAt: "2026-12-23T14:00:00Z",
        },
      },
    });

    const appConfig = {
      server: { origin: "https://myoxus.example.com/" },
      auth: { scim: { enabled: false } },
    } as unknown as AppConfig;

    render(
      <MyoxusUIProvider>
        <ScimSettingsTab appConfig={appConfig} />
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("scim-endpoint-url").textContent).toBe(
      "https://myoxus.example.com/scim/v2",
    );
    expect(screen.getByTestId("scim-token-row-tok-1").textContent).toContain(
      "scim_1234567••••••••",
    );

    // 1. Toggle SCIM enabled
    const switchInput = screen
      .getByTestId("scim-enabled-switch-row")
      .querySelector("input[type='checkbox']") as HTMLInputElement;
    fireEvent.click(switchInput);
    await waitFor(() =>
      expect(updateConfigMock).toHaveBeenCalledWith({
        updates: [{ module: "auth", key: "scim.enabled", value: true }],
      }),
    );
    await waitFor(() => expect(swrMutateMock).toHaveBeenCalled());
    const matcher = swrMutateMock.mock.calls[0]?.[0] as (
      key: unknown,
    ) => boolean;
    expect(typeof matcher).toBe("function");
    expect(
      matcher(["admin-graphql", "adminConfigValuesQuery", undefined]),
    ).toBe(true);
    expect(matcher(["admin-graphql", "otherQuery", undefined])).toBe(false);

    // 2. Generate token -> shows plaintext once -> clears secret when closed
    fireEvent.click(screen.getByTestId("scim-generate-token-button"));
    const labelInput = await screen.findByTestId("scim-token-label-input");
    fireEvent.change(labelInput, {
      target: { value: "Okta Provisioner" },
    });
    fireEvent.click(screen.getByTestId("scim-create-token-confirm"));
    await waitFor(() =>
      expect(screen.getByTestId("scim-plaintext-token").textContent).toBe(
        "scim_super_secret_once_token_value",
      ),
    );
    fireEvent.click(screen.getByTestId("scim-secret-done-button"));
    await waitFor(() =>
      expect(screen.queryByTestId("scim-plaintext-token")).toBeNull(),
    );

    // 3. Revoke active token via confirmation modal
    fireEvent.click(screen.getByTestId("scim-revoke-token-tok-1"));
    const confirmRevoke = await screen.findByTestId(
      "scim-revoke-confirm-button",
    );
    fireEvent.click(confirmRevoke);
    await waitFor(() =>
      expect(revokeTokenMock).toHaveBeenCalledWith({ id: "tok-1" }),
    );
  });
});
