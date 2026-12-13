// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { GraphQLError } from "@myoxus/error";
import {
  workspaceOverviewSettingsQuery,
  updateWorkspaceOverviewMutation,
} from "@myoxus/graphql";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useRef, useState } from "react";
import { SWRConfig, useSWRConfig } from "swr";
import { afterEach, expect, test, vi } from "vitest";
import { WorkspaceOverviewConfiguration } from "./configuration";

const fixture = vi.hoisted(() => ({ services: {} as Record<string, unknown> }));
vi.mock("@myoxus/infra", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@myoxus/infra")>()),
  useServices: () => fixture.services,
}));
vi.mock("@myoxus/i18n", async () =>
  (
    await import("../../../../modules/database/test-i18n-mock")
  ).createDatabaseTestI18nModule(),
);
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

test("configuration preserves drafts through refresh and failed saves, and advances only confirmed revisions", async () => {
  let current = {
    revision: 1,
    folderIds: ["removed-folder"] as string[] | null,
    registerPresentation: null as unknown,
    folders: [{ folderId: "other-scope", registerPresentation: null }],
  };
  let failRead = false;
  const writes: Array<{
    expectedRevision: number;
    folderIds?: string[] | null;
    registerPresentation?: unknown;
  }> = [];
  const workspaceService = {
    workspace: { id: "workspace", flavour: "myoxus-cloud", openOptions: {} },
  } as unknown as WorkspaceService;
  const gql = vi.fn(
    async ({
      query,
      variables,
    }: {
      query: { id: string };
      variables: { input?: { overview: (typeof writes)[number] } };
    }) => {
      if (query.id === workspaceOverviewSettingsQuery.id) {
        if (failRead) throw new Error("Reload interrupted");
        return {
          workspace: {
            id: "workspace",
            overviewSettings: structuredClone(current),
          },
        };
      }
      if (query.id !== updateWorkspaceOverviewMutation.id || !variables.input)
        throw new Error("Unexpected operation");
      const patch = variables.input.overview;
      writes.push(structuredClone(patch));
      if (writes.length === 1) throw new Error("Connection interrupted");
      if (patch.expectedRevision !== current.revision)
        throw new GraphQLError("Stale settings", {
          extensions: { name: "WORKSPACE_OVERVIEW_REVISION_CONFLICT" },
        });
      current = {
        ...current,
        revision: current.revision + 1,
        folderIds:
          patch.folderIds !== undefined ? patch.folderIds : current.folderIds,
      };
      return {
        updateWorkspace: {
          id: "workspace",
          overviewSettings: structuredClone(current),
        },
      };
    },
  );
  const server = {
    id: "server",
    baseUrl: "http://workspace.test",
    account$: new LiveData({ id: "owner" }),
    gql,
  };
  fixture.services = {
    workspaceService,
    tagService: { tagList: { catalogState$: new LiveData({ tags: [] }) } },
    documentMetadataCacheService: {
      watchIndexLookups: () =>
        new LiveData({ statusLabels: {}, documentTypeLabels: {} }),
      hydrateIndexLookups: async () => ({
        statusLabels: {},
        documentTypeLabels: {},
      }),
    },
    workspaceServerService: { server$: new LiveData(server) },
    organizeService: {
      folderTree: { rootFolder: { sortedChildren$: new LiveData([]) } },
    },
  };
  const onSaved = vi.fn();
  let refresh: ReturnType<typeof useSWRConfig>["mutate"];
  function Journey() {
    refresh = useSWRConfig().mutate;
    const [open, setOpen] = useState(false);
    const [session, setSession] = useState(0);
    const trigger = useRef<HTMLButtonElement>(null);
    return (
      <>
        <button
          ref={trigger}
          onClick={() => {
            setSession((value) => value + 1);
            setOpen(true);
          }}
        >
          Configure
        </button>
        <WorkspaceOverviewConfiguration
          key={session}
          open={open}
          scopeTitle="Workspace"
          onOpenChange={setOpen}
          onSaved={onSaved}
          returnFocusRef={trigger}
        />
      </>
    );
  }
  render(
    <SWRConfig value={{ provider: () => new Map(), shouldRetryOnError: false }}>
      <MyoxusUIProvider>
        <Journey />
      </MyoxusUIProvider>
    </SWRConfig>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Configure" }));
  expect(
    (await screen.findAllByText("Unavailable folder")).length,
  ).toBeGreaterThan(0);
  expect(screen.queryByRole("button", { name: "Choose document" })).toBeNull();
  expect(
    screen.getByRole("button", { name: "Save" }).hasAttribute("disabled"),
  ).toBe(true);
  fireEvent.click(screen.getByRole("switch", { name: "Show all folders" }));
  expect(
    screen.getByRole("button", { name: "Save" }).hasAttribute("disabled"),
  ).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(writes).toEqual([]);
  await waitFor(() =>
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "Configure" }),
    ),
  );

  fireEvent.click(screen.getByRole("button", { name: "Configure" }));
  expect(
    (await screen.findAllByText("Unavailable folder")).length,
  ).toBeGreaterThan(0);
  expect(
    (
      screen.getByRole("switch", {
        name: "Show all folders",
      }) as HTMLInputElement
    ).checked,
  ).toBe(false);
  expect(
    screen.getByRole("button", { name: "Save" }).hasAttribute("disabled"),
  ).toBe(true);
  // Toggle "Show all folders" to make a dirty draft (`folderIds: null`).
  fireEvent.click(screen.getByRole("switch", { name: "Show all folders" }));
  expect(
    screen.getByRole("button", { name: "Save" }).hasAttribute("disabled"),
  ).toBe(false);
  current = {
    ...current,
    revision: 2,
    folderIds: ["concurrent-folder"],
  };
  await act(async () => {
    await refresh!(
      [
        workspaceOverviewSettingsQuery.id,
        server.id,
        server.baseUrl,
        "owner",
        "workspace",
      ],
      {
        workspace: {
          id: "workspace",
          overviewSettings: structuredClone(current),
        },
      },
      { revalidate: false },
    );
  });
  // Background refresh must not clobber the active draft.
  expect(
    (
      screen.getByRole("switch", {
        name: "Show all folders",
      }) as HTMLInputElement
    ).checked,
  ).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await screen.findByText(
    "The settings could not be saved. Your draft is preserved; try again.",
  );
  expect(
    screen.getByRole("button", { name: "Save" }).hasAttribute("disabled"),
  ).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await screen.findByText(
    "These settings changed elsewhere. Your draft is preserved. Reloading discards it and loads the current settings.",
  );
  expect(
    screen.queryByRole("button", { name: "Reload settings" }),
  ).not.toBeNull();
  failRead = true;
  fireEvent.click(screen.getByRole("button", { name: "Reload settings" }));
  await screen.findByText("The overview could not be loaded.");
  failRead = false;
  fireEvent.click(screen.getByRole("button", { name: "Reload settings" }));
  await waitFor(() =>
    expect(
      (
        screen.getByRole("switch", {
          name: "Show all folders",
        }) as HTMLInputElement
      ).checked,
    ).toBe(false),
  );
  expect(
    screen.getByRole("button", { name: "Save" }).hasAttribute("disabled"),
  ).toBe(true);
  fireEvent.click(screen.getByRole("switch", { name: "Show all folders" }));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  fireEvent.click(screen.getByRole("button", { name: "Configure" }));
  await waitFor(() =>
    expect(
      (
        screen.getByRole("switch", {
          name: "Show all folders",
        }) as HTMLInputElement
      ).checked,
    ).toBe(true),
  );
  fireEvent.click(screen.getByRole("switch", { name: "Show all folders" }));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(2));
  expect(writes.map((patch) => patch.expectedRevision)).toEqual([1, 1, 2, 3]);
});
