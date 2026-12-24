// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { ServerDeploymentType, ServerFeature } from "@myoxus/graphql";
import { Framework } from "@myoxus/infra";
import { afterEach, describe, expect, test, vi } from "vitest";

import { ServerConfigStore } from "./server-config";
import { ServerListStore } from "./server-list";

function createStore(servers: Array<{ id: string; baseUrl: string }> = []) {
  const framework = new Framework();
  framework
    .store(ServerListStore, {
      getServerList: () => servers,
    } as unknown as ServerListStore)
    .store(ServerConfigStore, [ServerListStore]);
  return framework.provider().get(ServerConfigStore);
}

function baseServerConfigPayload(features: ServerFeature[] = []) {
  return {
    data: {
      serverConfig: {
        version: "1.0.0",
        baseUrl: "https://server.example",
        name: "Myoxus Server",
        features,
        type: "Standalone",
        deploymentType: ServerDeploymentType.Standalone,
        initialized: true,
        samlEnabled: false,
        samlDisplayName: null,
        calendarProviders: [],
        credentialsRequirement: {
          password: { minLength: 8, maxLength: 128 },
        },
        client: {
          downloadUrl: "https://downloads.example/myoxus",
          clipboardHttpFallback: false,
        },
        transcription: {
          enabled: false,
          configured: false,
          status: "disabled",
          maxInputBytes: 0,
          maxDurationSeconds: 0,
        },
        preview: {
          maxConcurrentRequests: 2,
          requestTimeoutMs: 10000,
          retryCount: 1,
        },
        i18n: {
          availableLocales: ["en", "de"],
          defaultLocale: "en",
        },
      },
    },
  };
}

function jsonResponse(payload: unknown, status = 200) {
  return new Response(JSON.stringify(payload), {
    status,
    headers: { "content-type": "application/json" },
  });
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("ServerConfigStore client compatibility handshake", () => {
  test("fetches serverConfigQuery unchanged and reads optional clientCompatibility separately in Electron", async () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: true,
      appVersion: "0.42.7",
    });

    const requestedOps: string[] = [];
    const requestedQueries: string[] = [];
    const fetchMock = vi.fn(async (_input: unknown, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}")) as {
        operationName?: string;
        query?: string;
      };
      requestedOps.push(body.operationName ?? "");
      requestedQueries.push(body.query ?? "");
      if (body.operationName === "serverConfig") {
        return jsonResponse(baseServerConfigPayload([ServerFeature.OAuth]));
      }
      if (body.operationName === "oauthProviders") {
        return jsonResponse({ data: { serverConfig: { oauthProviders: [] } } });
      }
      if (body.operationName === "serverClientCompatibility") {
        return jsonResponse({
          data: {
            serverConfig: {
              clientCompatibility: {
                minDesktopVersion: "0.41.5",
                minWebSocketProtocolVersion: "0.41.5",
              },
            },
          },
        });
      }
      throw new Error(`Unexpected operation: ${body.operationName}`);
    });
    vi.stubGlobal("fetch", fetchMock);

    const store = createStore();
    const result = await store.fetchServerConfig("https://server.example");

    expect(requestedOps[0]).toBe("serverConfig");
    expect(requestedQueries[0]).not.toContain("clientCompatibility");
    expect(requestedOps).toContain("oauthProviders");
    expect(requestedOps).toContain("serverClientCompatibility");
    expect(result.clientCompatibility).toEqual({
      minDesktopVersion: "0.41.5",
      minWebSocketProtocolVersion: "0.41.5",
    });
  });

  test("degrades gracefully when an older 0.42.x server rejects unknown clientCompatibility field", async () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: true,
      appVersion: "0.42.7",
    });

    const fetchMock = vi.fn(async (_input: unknown, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}")) as {
        operationName?: string;
      };
      if (body.operationName === "serverConfig") {
        return jsonResponse(baseServerConfigPayload());
      }
      if (body.operationName === "serverClientCompatibility") {
        return jsonResponse({
          errors: [
            {
              message:
                'Unknown field "clientCompatibility" on type "ServerConfigType".',
            },
          ],
        });
      }
      throw new Error(`Unexpected operation: ${body.operationName}`);
    });
    vi.stubGlobal("fetch", fetchMock);

    const store = createStore();
    const result = await store.fetchServerConfig("https://legacy.example");

    expect(result.name).toBe("Myoxus Server");
    expect(result.oauthProviders).toEqual([]);
    expect(result.clientCompatibility).toBeUndefined();
  });

  test("never issues serverClientCompatibilityQuery in Browser Web", async () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: false,
      appVersion: "0.42.7",
    });

    const requestedOps: string[] = [];
    const fetchMock = vi.fn(async (_input: unknown, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}")) as {
        operationName?: string;
      };
      requestedOps.push(body.operationName ?? "");
      if (body.operationName === "serverConfig") {
        return jsonResponse(baseServerConfigPayload());
      }
      throw new Error(`Unexpected operation: ${body.operationName}`);
    });
    vi.stubGlobal("fetch", fetchMock);

    const store = createStore();
    const result = await store.fetchServerConfig("https://web.example");

    expect(requestedOps).toEqual(["serverConfig"]);
    expect(result.clientCompatibility).toBeUndefined();
  });

  test("propagates caller AbortSignal cancellation during optional compatibility read", async () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: true,
      appVersion: "0.42.7",
    });

    const controller = new AbortController();
    const fetchMock = vi.fn(async (_input: unknown, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}")) as {
        operationName?: string;
      };
      if (body.operationName === "serverConfig") {
        return jsonResponse(baseServerConfigPayload());
      }
      controller.abort();
      throw new DOMException("Aborted", "AbortError");
    });
    vi.stubGlobal("fetch", fetchMock);

    const store = createStore();
    await expect(
      store.fetchServerConfig("https://abort.example", controller.signal),
    ).rejects.toThrow();
  });

  test("maps blank or whitespace-only clientCompatibility fields to undefined", async () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: true,
      appVersion: "0.42.7",
    });

    const fetchMock = vi.fn(async (_input: unknown, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}")) as {
        operationName?: string;
      };
      if (body.operationName === "serverConfig") {
        return jsonResponse(baseServerConfigPayload());
      }
      if (body.operationName === "serverClientCompatibility") {
        return jsonResponse({
          data: {
            serverConfig: {
              clientCompatibility: {
                minDesktopVersion: "   ",
                minWebSocketProtocolVersion: "0.41.5",
              },
            },
          },
        });
      }
      throw new Error(`Unexpected operation: ${body.operationName}`);
    });
    vi.stubGlobal("fetch", fetchMock);

    const store = createStore();
    const result = await store.fetchServerConfig("https://blank.example");

    expect(result.clientCompatibility).toBeUndefined();
  });
});
