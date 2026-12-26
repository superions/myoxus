/** @vitest-environment happy-dom */
// SPDX-License-Identifier: AGPL-3.0-or-later

import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import {
  createDocExplorerContext,
  DEFAULT_DISPLAY_PREFERENCES,
  DocExplorerContext,
  MixId,
} from "../pages-view/explorer-model";
import { resolveListDensity } from "../explorer-items-view";
import {
  applySelectionRange,
  CardViewDoc,
  ListViewDoc,
} from "../pages-view/explorer-doc-item";
import { PublicStatusTag } from "../../page-list/components/public-status-tag";
import { PublicDocMode } from "@myoxus/graphql";

const mounts = vi.hoisted(() => ({
  favorite: vi.fn(),
  tab: vi.fn(),
}));
const doc$ = new LiveData({ id: "page" });
const title$ = new LiveData("Persisted page");
vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useService: (service: { name: string }) => {
    if (service.name === "DocsService")
      return {
        list: {
          doc$: () => doc$,
          primaryMode$: () => new LiveData(undefined),
          getPrimaryMode: () => undefined,
        },
      };
    if (service.name === "DocumentMetadataCacheService")
      return { watchIndexState: () => new LiveData({ phase: "unloaded" }) };
    if (service.name === "DocDisplayMetaService")
      return { title$: () => title$ };
    if (service.name === "WorkspaceService")
      return { workspace: { flavour: "cloud" } };
    if (service.name === "WorkspacePropertyService")
      return { sortedProperties$: new LiveData([]) };
    if (service.name === "DefaultServerService")
      return { server$: new LiveData(null) };
    if (service.name === "GlobalContextService")
      return { globalContext: { serverId: { $: new LiveData(null) } } };
    if (service.name === "ServersService")
      return { server$: () => new LiveData(null) };
    throw new Error(`Unexpected row service: ${service.name}`);
  },
}));
vi.mock("@myoxus/i18n", async (original) => ({
  ...(await original<typeof import("@myoxus/i18n")>()),
  useI18n: () =>
    new Proxy(
      { t: (key: string) => key },
      {
        get: (target, key: string) => (key === "t" ? target.t : () => key),
      },
    ),
}));
vi.mock("./public-status-action", () => ({
  AllDocsPublicStatusAction: () => null,
  ExplorerWorkspaceSettingsPermissionProvider: ({
    children,
  }: {
    children: React.ReactNode;
  }) => children,
}));
let previewLoaded = true;
vi.mock("../../page-list/preview-surface", () => ({
  PagePreview: (props: {
    emptyFallback?: React.ReactNode;
    fallback?: React.ReactNode;
  }) => {
    return previewLoaded ? props.emptyFallback : props.fallback;
  },
}));
vi.mock("../pages-view/explorer-actions", () => {
  const actions = [
    {
      key: "quickFavorite",
      name: "Favorite",
      Component: () => {
        mounts.favorite();
        return <button>Favorite</button>;
      },
    },
    {
      key: "quickTab",
      name: "Open tab",
      Component: () => {
        mounts.tab();
        return <button>Open tab</button>;
      },
    },
  ];
  return {
    quickActions: actions,
    listQuickActions: actions,
    MoreMenuButton: () => null,
    MoreMenuContent: () => null,
  };
});
afterEach(() => {
  previewLoaded = true;
  cleanup();
  vi.clearAllMocks();
});

test("a list row without a preview has no invisible subtitle", () => {
  previewLoaded = true;
  const context = createDocExplorerContext({
    showDocIcon: false,
    showDocPreview: true,
    showDragHandle: false,
  });
  const { container } = render(
    <MyoxusUIProvider>
      <DocExplorerContext.Provider value={context}>
        <ListViewDoc docId="page" groupId="all" />
      </DocExplorerContext.Provider>
    </MyoxusUIProvider>,
  );
  expect(screen.getByTestId("doc-list-item-title").textContent).toBe(
    "Persisted page",
  );
  expect(container.textContent).not.toContain("\u00a0");
});

test("reserves one loading line height while a cloud list snippet is pending", () => {
  previewLoaded = false;
  const context = createDocExplorerContext({
    showDocIcon: false,
    showDocPreview: true,
    showDragHandle: false,
  });
  const { container } = render(
    <MyoxusUIProvider>
      <DocExplorerContext.Provider value={context}>
        <ListViewDoc docId="page" groupId="all" />
      </DocExplorerContext.Provider>
    </MyoxusUIProvider>,
  );
  const placeholder = container.querySelector(
    '[data-myoxus-preview-loading="true"]',
  );
  expect(placeholder).not.toBeNull();
  expect(placeholder?.getAttribute("aria-hidden")).toBe("true");
  expect(placeholder?.textContent).toBe("\u00a0");
});

test.each([ListViewDoc, CardViewDoc])(
  "%s mounts only configured actions and reacts to preference changes",
  (Row) => {
    const context = createDocExplorerContext({
      showDocIcon: false,
      showDocPreview: false,
      showDragHandle: false,
      quickFavorite: true,
      quickTab: false,
    });
    render(
      <MyoxusUIProvider>
        <DocExplorerContext.Provider value={context}>
          <Row docId="page" groupId="all" />
        </DocExplorerContext.Provider>
      </MyoxusUIProvider>,
    );
    expect(screen.getByRole("button", { name: "Favorite" }).textContent).toBe(
      "Favorite",
    );
    expect(mounts.favorite).toHaveBeenCalled();
    expect(mounts.tab).not.toHaveBeenCalled();
    act(() =>
      context.displayPreference$.next({
        ...context.displayPreference$.value,
        quickTab: true,
      }),
    );
    expect(screen.getByRole("button", { name: "Open tab" }).textContent).toBe(
      "Open tab",
    );
    expect(mounts.tab).toHaveBeenCalled();
  },
);

test("applySelectionRange includes ungrouped rows whose groupId is an empty string", () => {
  const groups = [{ key: "", items: ["doc-1", "doc-2", "doc-3"] }];
  const anchor = MixId.create("", "doc-1");
  const cursor = MixId.create("", "doc-3");

  const next = applySelectionRange(groups, ["doc-1"], anchor, cursor);

  expect(next).toEqual(["doc-1", "doc-2", "doc-3"]);
});

test("resolveListDensity maps smooth compact/medium/regular tiers (GVQ-A05)", () => {
  expect(resolveListDensity(0)).toBe("regular");
  expect(resolveListDensity(620)).toBe("compact");
  expect(resolveListDensity(621)).toBe("medium");
  expect(resolveListDensity(900)).toBe("medium");
  expect(resolveListDensity(901)).toBe("regular");
});

test("quickPublicStatus defaults false across list/grid/masonry and PublicStatusTag switches lock vs globe", () => {
  expect(DEFAULT_DISPLAY_PREFERENCES.list.quickPublicStatus).toBe(false);
  expect(DEFAULT_DISPLAY_PREFERENCES.grid.quickPublicStatus).toBe(false);
  expect(DEFAULT_DISPLAY_PREFERENCES.masonry.quickPublicStatus).toBe(false);

  const { rerender } = render(
    <MyoxusUIProvider>
      <PublicStatusTag data-testid="pub-tag" mode={null} />
    </MyoxusUIProvider>,
  );
  const privateBtn = screen.getByTestId("pub-tag");
  expect(privateBtn.dataset.public).toBe("false");
  const privateSvg = privateBtn.querySelector("svg")?.innerHTML ?? "";

  rerender(
    <MyoxusUIProvider>
      <PublicStatusTag data-testid="pub-tag" mode={PublicDocMode.Page} />
    </MyoxusUIProvider>,
  );
  const publicBtn = screen.getByTestId("pub-tag");
  expect(publicBtn.dataset.public).toBe("true");
  const publicSvg = publicBtn.querySelector("svg")?.innerHTML ?? "";
  expect(privateSvg.length).toBeGreaterThan(0);
  expect(publicSvg.length).toBeGreaterThan(0);
  expect(privateSvg).not.toBe(publicSvg);
});
