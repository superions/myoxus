// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom
import { UserFriendlyError } from "@myoxus/error";
import { Framework, LiveData, MemoryMemento } from "@myoxus/infra";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { DocumentLifecycleStore } from "../../doc/stores/document-lifecycle";
import type { Server } from "../../server/entities/server";
import { WorkspaceServerService } from "../../server/services/workspace-server";
import { GlobalState } from "../../storage";
import { WorkspaceService } from "../../workspace";
import { GuardService } from "../services/guard";
import { GuardStore } from "./guard";

const cleanups: (() => void)[] = [];
beforeEach(() => {
  vi.stubGlobal("BUILD_CONFIG", { ...BUILD_CONFIG, isElectron: true });
});
afterEach(() => {
  cleanups
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose());
  vi.unstubAllGlobals();
});

function setup(
  state = new MemoryMemento(),
  options: {
    server?: string;
    origin?: string;
    account?: string;
    workspace?: string;
  } = {},
) {
  const account$ = new LiveData<{ id: string } | null>({
    id: options.account ?? "account-a",
  });
  const gql = vi.fn(async () => ({
    workspace: { doc: { permissions: { Doc_Read: true, Doc_Update: true } } },
  }));
  const server = {
    id: options.server ?? "server-a",
    baseUrl: options.origin ?? "https://first.example",
    account$,
    gql,
  } as unknown as Server;
  const server$ = new LiveData(server);
  const framework = new Framework();
  framework
    .impl(GlobalState, state)
    .service(WorkspaceService, {
      workspace: {
        id: options.workspace ?? "workspace-a",
        flavour: server.id,
        openOptions: {},
      },
    } as WorkspaceService)
    .service(WorkspaceServerService, {
      server$,
      get server() {
        return server$.value;
      },
    } as WorkspaceServerService)
    .store(GuardStore, [WorkspaceService, WorkspaceServerService, GlobalState])
    .service(GuardService, [GuardStore, WorkspaceService]);
  const provider = framework.provider();
  const store = provider.get(GuardStore);
  const guard = provider.get(GuardService);
  const read$ = guard.can$("Doc_Read", "doc-a");
  const subscription = read$.subscribe();
  const dispose = () => {
    subscription.unsubscribe();
    guard.dispose();
    store.dispose();
  };
  cleanups.push(dispose);
  return { store, guard, read$, account$, gql, state, dispose };
}

function failure(name: "NETWORK_ERROR" | "ACCESS_DENIED") {
  return new UserFriendlyError({
    name,
    type: name,
    code: name,
    status: name === "NETWORK_ERROR" ? 504 : 403,
    message: name,
  });
}

test("the consuming guard restores confirmed rights after restart, retains them offline, and applies reconnect revocation", async () => {
  const first = setup();
  expect(first.read$.value).toBeUndefined();
  await first.store.getDocPermissions("doc-a");
  expect(first.read$.value).toBe(true);
  first.dispose();
  const restarted = setup(first.state);
  expect(restarted.read$.value).toBe(true);
  expect(restarted.guard.can$("Doc_Read", "unknown-doc").value).toBeUndefined();
  restarted.gql.mockRejectedValueOnce(failure("NETWORK_ERROR"));
  await expect(restarted.guard.can("Doc_Update", "doc-a")).resolves.toBe(true);
  expect(restarted.read$.value).toBe(true);
  restarted.gql.mockResolvedValueOnce({
    workspace: { doc: { permissions: { Doc_Read: false, Doc_Update: false } } },
  });
  await restarted.store.getDocPermissions("doc-a");
  expect(restarted.read$.value).toBe(false);
  restarted.dispose();
  expect(setup(first.state).read$.value).toBe(false);
});

test("only an authorized standard Page restores its desktop route across offline restart", async () => {
  const first = setup();
  first.guard.confirmDesktopPage("doc-a");
  expect(first.guard.hasConfirmedDesktopPage("doc-a")).toBe(false);
  await first.store.getDocPermissions("doc-a");
  expect(first.guard.hasConfirmedDesktopPage("doc-a")).toBe(false);
  first.guard.confirmDesktopPage("doc-a");
  await first.store.getDocPermissions("doc-a");
  first.dispose();
  const next = setup(first.state);
  next.gql.mockRejectedValueOnce(failure("NETWORK_ERROR"));
  await expect(next.guard.can("Doc_Read", "doc-a")).resolves.toBe(true);
  expect(next.guard.hasConfirmedDesktopPage("doc-a")).toBe(true);
  expect(next.guard.hasConfirmedDesktopPage("doc-b")).toBe(false);
  expect(
    setup(first.state, { account: "another" }).guard.hasConfirmedDesktopPage(
      "doc-a",
    ),
  ).toBe(false);
  next.gql.mockRejectedValueOnce(failure("ACCESS_DENIED"));
  await expect(next.guard.can("Doc_Read", "doc-a")).rejects.toThrow();
  expect(next.guard.hasConfirmedDesktopPage("doc-a")).toBe(false);
  await next.store.getDocPermissions("doc-a");
  expect(next.guard.hasConfirmedDesktopPage("doc-a")).toBe(false);
  next.guard.confirmDesktopPage("doc-a");
  next.account$.next(null);
  expect(next.guard.hasConfirmedDesktopPage("doc-a")).toBe(false);
});

test("server, origin, account, workspace and document boundaries never reuse a different owner's grant", async () => {
  const original = setup();
  await original.store.getDocPermissions("doc-a");
  for (const options of [
    { server: "server-b" },
    { origin: "https://second.example" },
    { account: "account-b" },
    { workspace: "workspace-b" },
  ]) {
    expect(setup(original.state, options).read$.value).toBeUndefined();
  }
  expect(original.guard.can$("Doc_Read", "doc-b").value).toBeUndefined();
  original.account$.next(null);
  expect(original.read$.value).toBeUndefined();
  original.account$.next({ id: "account-a" });
  expect(original.read$.value).toBeUndefined();
});

test("an old account response cannot restore a grant even after logout and login as the same account", async () => {
  const owner = setup();
  let resolve!: (value: Awaited<ReturnType<typeof owner.gql>>) => void;
  owner.gql.mockImplementationOnce(
    () =>
      new Promise((done) => {
        resolve = done;
      }),
  );
  const pending = owner.store.getDocPermissions("doc-a");
  owner.account$.next(null);
  owner.account$.next({ id: "account-a" });
  resolve({
    workspace: { doc: { permissions: { Doc_Read: true, Doc_Update: true } } },
  });
  await expect(pending).rejects.toThrow("account changed");
  expect(owner.read$.value).toBeUndefined();
  expect(owner.state.keys()).toEqual([]);
});

test("server denial closes the cached editor rather than falling back to a previous grant", async () => {
  const owner = setup();
  await owner.store.getDocPermissions("doc-a");
  owner.gql.mockRejectedValueOnce(failure("ACCESS_DENIED"));
  await expect(owner.guard.can("Doc_Read", "doc-a")).rejects.toThrow(
    "ACCESS_DENIED",
  );
  expect(owner.read$.value).toBe(false);
  expect(owner.guard.can$("Doc_Update", "doc-a").value).toBe(false);
});

test("Browser Web does not restore or persist desktop grants and still loads server permissions", async () => {
  const desktop = setup();
  await desktop.store.getDocPermissions("doc-a");
  desktop.dispose();
  vi.stubGlobal("BUILD_CONFIG", { ...BUILD_CONFIG, isElectron: false });
  const web = setup(desktop.state);
  expect(web.read$.value).toBeUndefined();
  web.gql.mockRejectedValueOnce(failure("NETWORK_ERROR"));
  await expect(web.guard.can("Doc_Read", "doc-a")).rejects.toThrow(
    "NETWORK_ERROR",
  );
  expect(web.read$.value).toBeUndefined();
  await expect(web.guard.can("Doc_Read", "doc-a")).resolves.toBe(true);
  expect(web.read$.value).toBe(true);
  expect(web.state.keys()).toHaveLength(1);
});

test("Browser Web reuses actor-filtered list permissions without a per-row request", () => {
  vi.stubGlobal("BUILD_CONFIG", { ...BUILD_CONFIG, isElectron: false });
  const web = setup();
  const publish$ = web.guard.can$("Doc_Publish", "doc-a");
  const subscription = publish$.subscribe();
  web.guard.primeIndexedDocPermissions([
    { docId: "internal-a", externalId: "doc-a", canPublish: true },
  ]);

  expect(publish$.value).toBe(true);
  web.guard.revalidateDocPermissionIfMissing("Doc_Publish", "doc-a");
  expect(web.gql).not.toHaveBeenCalled();

  web.guard.primeIndexedDocPermissions([
    { docId: "internal-a", externalId: "doc-a", canPublish: false },
  ]);
  expect(publish$.value).toBe(false);

  web.guard.primeIndexedDocPermissions([]);
  expect(publish$.value).toBeUndefined();

  subscription.unsubscribe();
});

test("GuardService defers local-create doc checks until available, stops on terminal 403, and coalesces workspace bursts", async () => {
  vi.stubGlobal("BUILD_CONFIG", { ...BUILD_CONFIG, isElectron: false });
  const state = new MemoryMemento();
  const account$ = new LiveData<{ id: string } | null>({ id: "account-a" });
  const gql = vi.fn(async (req: { query: unknown }) => {
    const queryStr = String(
      (req.query as { query?: string })?.query ?? req.query,
    );
    if (queryStr.includes("getWorkspaceInfo")) {
      return {
        workspace: {
          permissions: {
            Workspace_CreateDoc: true,
            Workspace_Settings_Update: true,
          },
        },
      };
    }
    return {
      workspace: { doc: { permissions: { Doc_Read: true, Doc_Update: true } } },
    };
  });
  const server = {
    id: "server-a",
    baseUrl: "https://first.example",
    account$,
    gql,
  } as unknown as Server;
  const server$ = new LiveData(server);
  const framework = new Framework();
  framework
    .impl(GlobalState, state)
    .store(DocumentLifecycleStore)
    .service(WorkspaceService, {
      workspace: { id: "workspace-a", flavour: server.id, openOptions: {} },
    } as WorkspaceService)
    .service(WorkspaceServerService, {
      server$,
      get server() {
        return server$.value;
      },
    } as WorkspaceServerService)
    .store(GuardStore, [WorkspaceService, WorkspaceServerService, GlobalState])
    .service(GuardService, [GuardStore, WorkspaceService]);
  const provider = framework.provider();
  const lifecycle = provider.get(DocumentLifecycleStore);
  const guard = provider.get(GuardService);
  const store = provider.get(GuardStore);
  cleanups.push(() => {
    guard.dispose();
    store.dispose();
    lifecycle.dispose();
  });

  // 1. Local create in progress must not fire premature getDocRolePermissions.
  lifecycle.beginCreating("fresh-doc", "local");
  const read$ = guard.can$("Doc_Read", "fresh-doc");
  const sub = read$.subscribe();
  guard.revalidateCan("Doc_Read", "fresh-doc");
  await Promise.resolve();
  expect(gql).not.toHaveBeenCalled();

  // Completing server registration releases the single authoritative fetch.
  lifecycle.beginAvailableLifecycle("fresh-doc", "created");
  await vi.waitFor(() => expect(read$.value).toBe(true));
  expect(gql).toHaveBeenCalledTimes(1);

  // 2. Terminal 403 and absent-document replies must fail closed on Browser Web
  //    without entering a retry loop, clearing any prior grants.
  guard.primeIndexedDocPermissions([
    { docId: "denied-doc", externalId: "denied-doc", canPublish: true },
  ]);
  const deniedPublish$ = guard.can$("Doc_Publish", "denied-doc");
  const deniedPublishSub = deniedPublish$.subscribe();
  expect(deniedPublish$.value).toBe(true);

  gql.mockClear();
  const deniedRead$ = guard.can$("Doc_Read", "denied-doc");
  const deniedSub = deniedRead$.subscribe();
  gql.mockRejectedValueOnce(failure("ACCESS_DENIED"));
  guard.revalidateCan("Doc_Read", "denied-doc");
  await vi.waitFor(() => expect(deniedRead$.value).toBe(false));
  expect(deniedPublish$.value).toBeUndefined();
  await new Promise((resolve) => setTimeout(resolve, 400));
  expect(gql).toHaveBeenCalledTimes(1);
  deniedSub.unsubscribe();
  deniedPublishSub.unsubscribe();

  gql.mockClear();
  const missingRead$ = guard.can$("Doc_Read", "missing-doc");
  const missingSub = missingRead$.subscribe();
  gql.mockResolvedValueOnce({ workspace: { doc: null } } as never);
  guard.revalidateCan("Doc_Read", "missing-doc");
  await vi.waitFor(() => expect(missingRead$.value).toBe(false));
  await new Promise((resolve) => setTimeout(resolve, 400));
  expect(gql).toHaveBeenCalledTimes(1);
  missingSub.unsubscribe();

  // 2b. Transient 5xx errors must never latch a permanent denial on Browser Web.
  vi.useFakeTimers();
  try {
    gql.mockClear();
    const transientRead$ = guard.can$("Doc_Read", "transient-doc");
    const transientSub = transientRead$.subscribe();
    const serverError = new UserFriendlyError({
      name: "INTERNAL_SERVER_ERROR",
      type: "INTERNAL_SERVER_ERROR",
      code: "INTERNAL_SERVER_ERROR",
      status: 503,
      message: "Service Unavailable",
    });
    gql
      .mockRejectedValueOnce(serverError)
      .mockRejectedValueOnce(serverError)
      .mockRejectedValueOnce(serverError)
      .mockRejectedValueOnce(serverError);
    guard.revalidateCan("Doc_Read", "transient-doc");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(gql).toHaveBeenCalledTimes(4);
    expect(transientRead$.value).toBeUndefined();
    transientSub.unsubscribe();
  } finally {
    vi.useRealTimers();
  }

  // 2c. Expired session (401 / AUTHENTICATION_REQUIRED) stops retrying without
  //     overwriting an already-open document's Doc_Read grant into a false
  //     "You don't have permission" screen while the session-expiry banner
  //     prompts the user to sign in again.
  gql.mockClear();
  const authExpiredRead$ = guard.can$("Doc_Read", "fresh-doc");
  const authExpiredSub = authExpiredRead$.subscribe();
  expect(authExpiredRead$.value).toBe(true);
  gql.mockRejectedValueOnce(
    new UserFriendlyError({
      name: "AUTHENTICATION_REQUIRED",
      type: "AUTHENTICATION_REQUIRED",
      code: "AUTHENTICATION_REQUIRED",
      status: 401,
      message: "authentication required",
    }),
  );
  guard.revalidateCan("Doc_Read", "fresh-doc");
  await new Promise((resolve) => setTimeout(resolve, 400));
  expect(gql).toHaveBeenCalledTimes(1);
  expect(authExpiredRead$.value).toBe(true);
  authExpiredSub.unsubscribe();

  // 3. Burst workspace permission revalidations coalesce into one request.
  gql.mockClear();
  guard.revalidateCan("Workspace_Settings_Update");
  await vi.waitFor(() => expect(gql).toHaveBeenCalledTimes(1));
  guard.revalidateCan("Workspace_Settings_Update");
  guard.revalidateWorkspacePermissionIfMissing("Workspace_Settings_Update");
  await Promise.resolve();
  expect(gql).toHaveBeenCalledTimes(1);

  sub.unsubscribe();
});

test("Electron GuardStore does not persist synthetic denial while local create is pending", async () => {
  const state = new MemoryMemento();
  const account$ = new LiveData<{ id: string } | null>({ id: "user-1" });
  const server = {
    id: "server-1",
    baseUrl: "https://myoxus.example",
    account$,
    gql: vi.fn(async () => ({ workspace: { doc: null } })),
  } as unknown as Server;
  const server$ = new LiveData(server);
  const framework = new Framework();
  framework
    .impl(GlobalState, state)
    .store(DocumentLifecycleStore)
    .service(WorkspaceService, {
      workspace: { id: "workspace-a", flavour: server.id, openOptions: {} },
    } as WorkspaceService)
    .service(WorkspaceServerService, {
      server$,
      server,
    } as WorkspaceServerService)
    .store(GuardStore, [WorkspaceService, WorkspaceServerService, GlobalState]);
  const provider = framework.provider();
  const lifecycle = provider.get(DocumentLifecycleStore);
  const store = provider.get(GuardStore);
  cleanups.push(() => store.dispose());

  lifecycle.beginCreating("new-electron-doc", "local");
  await expect(store.getDocPermissions("new-electron-doc")).rejects.toThrow(
    "Document permissions unavailable",
  );
  // Persisted desktop snapshot must remain empty (no synthetic Doc_Read: false).
  expect(store.getConfirmedDocPermissions("new-electron-doc")).toEqual({});

  // Once creation completes, a real denial still writes the fail-closed denial.
  lifecycle.beginAvailableLifecycle("new-electron-doc", "created");
  await expect(store.getDocPermissions("new-electron-doc")).rejects.toThrow(
    "Document permissions unavailable",
  );
  expect(store.getConfirmedDocPermissions("new-electron-doc")).toEqual({
    Doc_Read: false,
    Doc_Update: false,
  });
});
