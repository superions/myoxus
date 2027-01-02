/** @vitest-environment happy-dom */
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Doc } from "yjs";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import type { DropTargetDropEvent } from "@myoxus/ui-facade";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  services: {} as Record<string, unknown>,
  optionalServices: new Map<unknown, unknown>(),
  home: vi.fn(),
  rootDrop: undefined as
    ((data: DropTargetDropEvent<MyoxusDNDData>) => void) | undefined,
  folderProps: new Map<
    string,
    {
      canAcceptChildDrop?: boolean;
      onDrop?: (data: DropTargetDropEvent<MyoxusDNDData>) => void;
    }
  >(),
  moveHere: vi.fn(),
  createFolder: vi.fn(),
}));
vi.mock("../../tree-row", async (original) => {
  const real = await original<typeof import("../../tree-row")>();
  const TreeNode = real.StructureTreeNode;
  return {
    ...real,
    StructureTreeNode: (props: Parameters<typeof TreeNode>[0]) => {
      if (props.dndData?.dropTarget?.at === "structure-tree:organize:root") {
        mocks.rootDrop = props.onDrop;
      }
      const entity = props.dndData?.draggable?.entity;
      if (entity?.type === "folder") {
        mocks.folderProps.set(entity.id, {
          canAcceptChildDrop: props.canAcceptChildDrop,
          onDrop: props.onDrop,
        });
      }
      return <TreeNode {...props} />;
    },
  };
});
vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useServices: () => mocks.services,
  useService: () => ({}),
  useServiceOptional: (token: unknown) => mocks.optionalServices.get(token),
}));
vi.mock("@myoxus/core/modules/organize", () => ({
  OrganizeService: class {},
  useFolderFileDrop: () => vi.fn(),
}));
vi.mock("@myoxus/core/modules/server", () => ({
  WorkspaceServerService: class {},
}));
vi.mock("@myoxus/core/modules/workspace", () => ({
  WorkspaceService: class {},
  WorkspacesService: class {},
}));
vi.mock("@myoxus/core/modules/dialogs", () => ({
  WorkspaceDialogService: class {},
}));
vi.mock("@myoxus/core/modules/doc", () => ({
  DocsService: class {},
}));
vi.mock("@myoxus/core/modules/doc-display-meta", () => ({
  DocDisplayMetaService: class {},
}));
vi.mock("@myoxus/core/modules/global-context", () => ({
  GlobalContextService: class {},
}));
vi.mock(
  "@myoxus/core/components/page-list/operation-menu-items/import",
  () => ({
    Import: () => null,
  }),
);
vi.mock(
  "@myoxus/core/components/workspace-content-operation/menu-items",
  () => ({
    WorkspaceContentOperationMenuItems: () => null,
  }),
);
vi.mock("@myoxus/core/modules/structure-tree", () => ({
  StructureTreeStateService: class {},
}));
vi.mock("@myoxus/core/modules/app-sidebar", () => ({
  AppSidebarService: class {},
}));
vi.mock("@myoxus/core/modules/explorer-icon/services/explorer-icon", () => ({
  ExplorerIconService: class {},
}));
vi.mock("@myoxus/core/modules/share-setting", async () => ({
  ...(await import("@myoxus/core/modules/share-setting/public-url")),
  WorkspaceShareSettingService: class {},
}));
vi.mock("@myoxus/core/components/hooks/use-navigate-helper", () => ({
  useNavigateHelper: () => ({ jumpToWorkspaceOverview: mocks.home }),
}));
vi.mock("@myoxus/core/components/guard", () => ({
  useGuard: () => true,
  Guard: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("@myoxus/core/modules/workbench", () => ({
  ViewBody: ({ children }: { children: ReactNode }) => children,
  ViewHeader: ({ children }: { children: ReactNode }) => children,
  ViewTitle: () => null,
  ViewIcon: () => null,
  WorkbenchLink: ({
    to,
    children,
    className,
  }: {
    to: string;
    children?: ReactNode;
    className?: string;
  }) => (
    <a href={String(to)} className={className}>
      {children}
    </a>
  ),
  WorkbenchService: class {},
}));
vi.mock("../../../../desktop/pages/workspace/overview/introduction", () => ({
  WorkspaceIntroduction: () => null,
}));
vi.mock("swr", () => ({
  useSWRConfig: () => ({ mutate: vi.fn() }),
  default: () => ({
    data: {
      workspace: {
        overview: {
          folder: null,
          breadcrumbs: [],
          children: [],
          introduction: null,
          introductionUnavailable: false,
          documents: [],
        },
        overviewSettings: {},
      },
    },
    isLoading: false,
    isValidating: false,
    mutate: vi.fn(),
  }),
}));
vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {},
      { get: (_, key) => (key === "language" ? "en" : () => String(key)) },
    ),
}));

import { DocsService } from "@myoxus/core/modules/doc";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { StructureTreeOrganizeTree } from "../../organize-tree";
import { StructureTreeNode, StructureTreeRoot } from "../../tree-row";
import { WorkspaceOverview } from "../../../../desktop/pages/workspace/overview";

const label = "com.myoxus.workspace-overview.";
let state: ReturnType<typeof makeState>;
let folders: Doc;
let root: Doc;
function makeState() {
  return {
    publiclyAccessible$: new LiveData<boolean | null>(true),
    isLoading$: new LiveData(false),
    error$: new LiveData<Error | null>(null),
    name$: new LiveData("Workspace A"),
    description$: new LiveData("Description"),
    public$: new LiveData(false),
    enableSharing$: new LiveData(true),
    setDescription: vi.fn(),
  };
}
beforeEach(() => {
  folders = new Doc({ guid: "db$folders" });
  root = new Doc({ guid: "workspace-a" });
  state = makeState();
  mocks.home.mockClear();
  mocks.moveHere.mockClear();
  mocks.createFolder.mockClear();
  mocks.rootDrop = undefined;
  mocks.folderProps.clear();
  mocks.optionalServices.clear();
  mocks.services = {
    workspaceService: {
      workspace: {
        id: "workspace-a",
        meta: { name: "Workspace A" },
        rootYDoc: root,
      },
    },
    documentMetadataCacheService: {
      watchIndexState: () => new LiveData({ generation: 0 }),
    },
    tagService: {
      tagList: {
        inventoryRevision$: new LiveData(0),
        catalogState$: new LiveData({ tags: [] }),
      },
    },
    workspaceDBService: { getWorkspaceDbDoc: () => folders },
    workspaceServerService: {
      server: { baseUrl: "https://example.test" },
      server$: new LiveData({
        id: "server",
        baseUrl: "https://example.test",
        account$: new LiveData({ id: "actor" }),
      }),
    },
    workbenchService: { workbench: { open: vi.fn() } },
    workspaceShareSettingService: { sharePreview: state },
    structureTreeStateService: {
      collapsed$: () => new LiveData(false),
      setCollapsed: vi.fn(),
    },
    organizeService: {
      activeFileDropImport$: new LiveData(null),
      recentlyImportedDocIds$: new LiveData(new Set<string>()),
      folderImportRevision$: new LiveData(0),
      folderTree: {
        rootFolder: {
          sortedChildren$: new LiveData([]),
          indexAt: () => "a0",
          moveHere: mocks.moveHere,
          createFolder: mocks.createFolder,
        },
        allFolderRows$: new LiveData([]),
        isLoading$: new LiveData(false),
      },
    },
    docsService: {
      docKinds$: () => new LiveData(new Map()),
      list: {
        docs$: new LiveData([]),
      },
    },
  };
});
afterEach(() => {
  cleanup();
  folders.destroy();
  root.destroy();
});
const tree = () => (
  <MyoxusUIProvider>
    <StructureTreeOrganizeTree chrome="folders" />
  </MyoxusUIProvider>
);

describe("workspace root navigation", () => {
  test("dropping an existing folder on Home moves its identity without creating a folder", () => {
    render(tree());
    if (!mocks.rootDrop)
      throw new Error("Workspace Home drop target was not rendered");
    act(() =>
      mocks.rootDrop!({
        source: { data: { entity: { type: "folder", id: "existing-folder" } } },
      } as DropTargetDropEvent<MyoxusDNDData>),
    );
    expect(mocks.moveHere).toHaveBeenCalledExactlyOnceWith(
      "existing-folder",
      "a0",
    );
    expect(mocks.createFolder).not.toHaveBeenCalled();
  });

  test("keeps Home internal and the public link independent for mouse and keyboard", () => {
    render(tree());
    const home = screen.getByRole("button", { name: "Workspace A" });
    const globe = screen.getByRole("link", {
      name: label + "public-status.globe",
    });
    expect(globe.getAttribute("href")).toBe(
      "https://example.test/public/workspace-a",
    );
    expect(globe.getAttribute("target")).toBe("_blank");
    expect(globe.getAttribute("rel")).toBe("noopener noreferrer");
    // Suppress browser navigation without stopping propagation through the real tree.
    globe.addEventListener("click", (event) => event.preventDefault());
    fireEvent.click(globe);
    fireEvent.keyDown(globe, { key: "Enter" });
    expect(mocks.home).not.toHaveBeenCalled();
    fireEvent.click(home);
    fireEvent.keyDown(home, { key: "Enter" });
    expect(mocks.home).toHaveBeenCalledTimes(2);
    expect(mocks.home).toHaveBeenLastCalledWith("workspace-a");
  });

  test("withdraws stale public links during revalidation and errors, then follows the fresh result", () => {
    render(tree());
    const link = () =>
      screen.queryByRole("link", { name: label + "public-status.globe" });
    expect(link()).not.toBeNull();
    act(() => state.isLoading$.next(true));
    expect(link()).toBeNull();
    act(() => {
      state.error$.next(new Error("Unavailable"));
      state.isLoading$.next(false);
    });
    expect(link()).toBeNull();
    act(() => {
      state.publiclyAccessible$.next(false);
      state.error$.next(null);
    });
    expect(link()).toBeNull();
    act(() => state.publiclyAccessible$.next(null));
    expect(link()).toBeNull();
    act(() => state.publiclyAccessible$.next(true));
    expect(link()).not.toBeNull();
  });

  test("switches both destinations with the workspace", () => {
    const view = render(tree());
    mocks.services.workspaceService = {
      workspace: { id: "workspace-b", meta: { name: "Workspace B" } },
    };
    view.rerender(tree());
    expect(screen.getByRole("link").getAttribute("href")).toBe(
      "https://example.test/public/workspace-b",
    );
    fireEvent.click(screen.getByRole("button", { name: "Workspace B" }));
    expect(mocks.home).toHaveBeenLastCalledWith("workspace-b");
  });

  test("renders compact tree rows, non-collapsible empty folders linking to overview without an empty placeholder, aligned disclosure slots, active highlight, auto-expand, context menu, and clean SVG props", async () => {
    const consoleErrorSpy = vi
      .spyOn(console, "error")
      .mockImplementation(() => {});
    try {
      const dialogOpen = vi.fn();
      const setCollapsed = vi.fn();
      const emptyMoveHere = vi.fn();
      const emptyCreateLink = vi.fn();
      const docLinkNode = {
        id: "node-doc-1",
        type$: new LiveData("doc"),
        data$: new LiveData<string | undefined>("doc-nested"),
        targetWorkspaceId$: new LiveData<string | undefined>(undefined),
        name$: new LiveData(""),
        sortedChildren$: new LiveData([]),
        indexAt: () => "a0",
        createFolder: vi.fn(),
        createLink: vi.fn(),
        moveHere: vi.fn(),
        rename: vi.fn(),
        delete: vi.fn(),
        beChildOf: () => false,
      };
      const emptyFolder = {
        id: "folder-empty",
        type$: new LiveData("folder"),
        data$: new LiveData<string | undefined>(undefined),
        targetWorkspaceId$: new LiveData<string | undefined>(undefined),
        name$: new LiveData("Empty Dir"),
        sortedChildren$: new LiveData([]),
        indexAt: () => "a0",
        createFolder: vi.fn(),
        createLink: emptyCreateLink,
        moveHere: emptyMoveHere,
        rename: vi.fn(),
        delete: vi.fn(),
        beChildOf: () => false,
      };
      const childFolder = {
        id: "folder-child",
        type$: new LiveData("folder"),
        data$: new LiveData<string | undefined>(undefined),
        targetWorkspaceId$: new LiveData<string | undefined>(undefined),
        name$: new LiveData("Nested Dir"),
        sortedChildren$: new LiveData([docLinkNode]),
        indexAt: () => "a0",
        createFolder: vi.fn(),
        createLink: vi.fn(),
        moveHere: vi.fn(),
        rename: vi.fn(),
        delete: vi.fn(),
        beChildOf: () => false,
      };
      const parentFolder = {
        id: "folder-parent",
        type$: new LiveData("folder"),
        data$: new LiveData<string | undefined>(undefined),
        targetWorkspaceId$: new LiveData<string | undefined>(undefined),
        name$: new LiveData("Parent Dir"),
        sortedChildren$: new LiveData([childFolder]),
        indexAt: () => "a0",
        createFolder: vi.fn(),
        createLink: vi.fn(),
        moveHere: vi.fn(),
        rename: vi.fn(),
        delete: vi.fn(),
        beChildOf: () => false,
      };

      const RawSvgDocIcon = (props: Record<string, unknown>) => (
        <svg data-testid="raw-doc-svg" {...props} />
      );

      mocks.optionalServices.set(WorkbenchService, {
        workbench: {
          open: vi.fn(),
          openDoc: vi.fn(),
          location$: new LiveData({
            pathname: "/overview",
            search: "?folder=folder-parent",
          }),
        },
      });
      mocks.optionalServices.set(WorkspaceDialogService, {
        open: dialogOpen,
      });

      mocks.services.favoriteService = {
        favoriteList: {
          isFavorite$: () => new LiveData(false),
          toggle: vi.fn(),
        },
      };
      mocks.services.docsService = {
        list: {
          doc$: () =>
            new LiveData({
              trash$: new LiveData(false),
              moveToTrash: vi.fn(),
            }),
        },
      };
      mocks.services.docDisplayMetaService = {
        title$: () => new LiveData("Nested Page"),
        icon$: () => new LiveData(RawSvgDocIcon),
      };
      mocks.services.globalContextService = {
        globalContext: {
          docId: { $: new LiveData<string | null>(null) },
        },
      };
      mocks.services.structureTreeStateService = {
        collapsed$: () => new LiveData(false),
        setCollapsed,
      };
      mocks.services.organizeService = {
        folderTree: {
          rootFolder: {
            sortedChildren$: new LiveData([parentFolder, emptyFolder]),
            indexAt: () => "a0",
            moveHere: mocks.moveHere,
            createFolder: mocks.createFolder,
          },
          folderPathForLinkedDoc: (docId: string) =>
            docId === "doc-nested" ? ["folder-parent", "folder-child"] : [],
          isLoading$: new LiveData(false),
        },
      };

      render(
        <MyoxusUIProvider>
          <StructureTreeOrganizeTree
            chrome="folders"
            currentDocId="doc-nested"
          />
        </MyoxusUIProvider>,
      );

      // Uses SidebarNavSectionHeading (not bare label) and compact-sidebar density on every row.
      expect(
        document.querySelector(
          '[data-myoxus-ui-role="sidebar-nav-section-heading"]',
        ),
      ).not.toBeNull();
      const rows = document.querySelectorAll<HTMLElement>(
        '[data-myoxus-ui-role="structure-tree-row"]',
      );
      expect(rows.length).toBe(5);
      for (const row of rows) {
        expect(row.dataset.myoxusUiVariant).toBe("compact-sidebar");
      }

      // Auto-expanded ancestor folders for active doc.
      expect(setCollapsed).toHaveBeenCalledWith(
        ["organize", "folder-folder-parent"],
        false,
      );
      expect(setCollapsed).toHaveBeenCalledWith(
        ["organize", "folder-folder-parent", "folder-folder-child"],
        false,
      );

      // Workspace Home root is never collapsible and does not reserve a level-0 disclosure spacer.
      const homeNode = screen.getByTestId(
        "structure-tree-workspace-workspace-a",
      );
      expect(
        homeNode.querySelector(
          ':scope > [data-myoxus-ui-role="structure-tree-content"] [data-testid="structure-tree-collapsed-button"]',
        ),
      ).toBeNull();
      expect(
        homeNode.querySelector(
          ':scope > [data-myoxus-ui-role="structure-tree-content"] [data-myoxus-ui-role="structure-tree-row-leading"] > span[aria-hidden="true"]',
        ),
      ).toBeNull();

      // Populated folder has a collapse button, links to its overview, and marks active state.
      const parentNode = screen.getByTestId(
        "structure-tree-folder-folder-parent",
      );
      const parentToggle = parentNode.querySelector<HTMLButtonElement>(
        ':scope > [data-myoxus-ui-role="structure-tree-content"] [data-testid="structure-tree-collapsed-button"]',
      );
      expect(parentToggle).not.toBeNull();
      expect(
        parentNode
          .querySelector(
            ':scope > [data-myoxus-ui-role="structure-tree-content"] a',
          )
          ?.getAttribute("href"),
      ).toBe("/overview?folder=folder-parent");
      expect(
        parentNode
          .querySelector(
            ':scope > [data-myoxus-ui-role="structure-tree-content"] [data-myoxus-ui-role="structure-tree-row"]',
          )
          ?.getAttribute("data-active"),
      ).toBe("true");

      // Clicking the collapse chevron toggles collapsed state cleanly.
      fireEvent.click(parentToggle!);
      expect(setCollapsed).toHaveBeenCalledWith(
        ["organize", "folder-folder-parent"],
        true,
      );

      // Empty folder is NOT collapsible, links to overview, aligns icon via disclosure spacer,
      // renders ZERO empty-child placeholders, and still accepts child drops.
      const emptyNode = screen.getByTestId(
        "structure-tree-folder-folder-empty",
      );
      expect(
        emptyNode.querySelector(
          '[data-testid="structure-tree-collapsed-button"]',
        ),
      ).toBeNull();
      expect(
        emptyNode
          .querySelector(
            ':scope > [data-myoxus-ui-role="structure-tree-content"] a',
          )
          ?.getAttribute("href"),
      ).toBe("/overview?folder=folder-empty");
      expect(
        emptyNode.querySelector(
          '[data-myoxus-ui-role="structure-tree-row-leading"] > span[aria-hidden="true"]',
        ),
      ).not.toBeNull();
      expect(
        document.querySelector(
          '[data-myoxus-ui-role="structure-tree-empty-child"]',
        ),
      ).toBeNull();
      expect(mocks.folderProps.get("folder-empty")?.canAcceptChildDrop).toBe(
        true,
      );
      act(() => {
        mocks.folderProps.get("folder-empty")?.onDrop?.({
          source: { data: { entity: { type: "doc", id: "doc-dropped" } } },
          treeInstruction: {
            type: "make-child",
            currentLevel: 1,
            indentPerLevel: 12,
          },
        } as DropTargetDropEvent<MyoxusDNDData>);
      });
      expect(emptyCreateLink).toHaveBeenCalledWith("doc", "doc-dropped", "a0");

      // Nested document leaf aligns icon via disclosure spacer and must not leak React props onto SVG.
      const docNode = screen.getByTestId("structure-tree-doc-doc-nested");
      expect(
        docNode.querySelector(
          '[data-myoxus-ui-role="structure-tree-row-leading"] > span[aria-hidden="true"]',
        ),
      ).not.toBeNull();
      const rawSvg = screen.getByTestId("raw-doc-svg");
      expect(rawSvg.hasAttribute("draggedover")).toBe(false);
      expect(rawSvg.hasAttribute("treeinstruction")).toBe(false);
      expect(rawSvg.hasAttribute("collapsed")).toBe(false);

      // Right-click context menu on a folder exposes Add docs / Add others / Delete at bottom.
      const parentContent = parentNode.querySelector<HTMLElement>(
        ':scope > [data-myoxus-ui-role="structure-tree-content"]',
      );
      fireEvent.contextMenu(parentContent!);
      const menuItems = await screen.findAllByRole("menuitem", {
        hidden: true,
      });
      const labels = menuItems.map((el) => el.textContent);
      expect(labels).toContain(
        "com.myoxus.rootAppSidebar.organize.folder.add-docs",
      );
      expect(labels).toContain(
        "com.myoxus.rootAppSidebar.organize.folder.add-others",
      );
      expect(labels.at(-1)).toBe("Delete");
      fireEvent.click(
        menuItems.find(
          (el) =>
            el.textContent ===
            "com.myoxus.rootAppSidebar.organize.folder.add-docs",
        )!,
      );
      expect(dialogOpen).toHaveBeenCalledWith(
        "doc-selector",
        { init: [] },
        expect.any(Function),
      );

      const reactDomWarnings = consoleErrorSpy.mock.calls
        .map((args) => args.join(" "))
        .filter((msg) =>
          /draggedOver|treeInstruction|non-boolean attribute/i.test(msg),
        );
      expect(reactDomWarnings).toEqual([]);
    } finally {
      consoleErrorSpy.mockRestore();
    }
  });

  test("indents childrenPlaceholder inside StructureTreeContent at child level when provided", () => {
    render(
      <MyoxusUIProvider>
        <StructureTreeRoot density="compact">
          <StructureTreeNode
            name="Remote linked folder"
            collapsed={false}
            collapsible
            childrenPlaceholder="Loading remote folder"
          />
        </StructureTreeRoot>
      </MyoxusUIProvider>,
    );

    const emptyChild = screen.getByText("Loading remote folder");
    const wrapper = emptyChild.closest<HTMLElement>(
      '[data-myoxus-ui-role="structure-tree-content"]',
    );
    expect(wrapper).not.toBeNull();
    expect(wrapper?.getAttribute("style")).toContain(
      "--myoxus-ui-structure-tree-indent: var(--mantine-spacing-md)",
    );
  });

  test("unfiled documents branch excludes templates and building blocks and waits for template metadata", () => {
    const ordinaryDoc = {
      id: "doc-ordinary",
      trash$: new LiveData(false),
      isTemplate$: new LiveData(false),
      title$: new LiveData("Normales Dokument"),
      meta$: new LiveData({ createDate: 1000, updatedDate: 2000 }),
    };
    const templateDoc = {
      id: "doc-template",
      trash$: new LiveData(false),
      isTemplate$: new LiveData(true),
      title$: new LiveData("Projektvorlage"),
      meta$: new LiveData({ createDate: 1000, updatedDate: 2000 }),
    };
    const buildingBlockDoc = {
      id: "doc-block",
      trash$: new LiveData(false),
      isTemplate$: new LiveData(true),
      title$: new LiveData("Hinweis-Baustein"),
      meta$: new LiveData({ createDate: 1000, updatedDate: 2000 }),
    };
    const docsById = new Map([
      [ordinaryDoc.id, ordinaryDoc],
      [templateDoc.id, templateDoc],
      [buildingBlockDoc.id, buildingBlockDoc],
    ]);
    const templateStates$ = new LiveData<
      ReadonlyMap<string, string | undefined> | undefined
    >(undefined);
    const journalDates$ = new LiveData<ReadonlyMap<string, string | undefined>>(
      new Map(),
    );
    const docsServiceMock = {
      list: {
        docs$: new LiveData([ordinaryDoc, templateDoc, buildingBlockDoc]),
        doc$: (id: string) => new LiveData(docsById.get(id)),
      },
      propertyValues$: (key: string) =>
        key === "isTemplate"
          ? templateStates$.asObservable()
          : journalDates$.asObservable(),
    };
    mocks.optionalServices.set(DocsService, docsServiceMock);
    mocks.services.docsService = docsServiceMock;
    mocks.services.docDisplayMetaService = {
      title$: (id: string) =>
        new LiveData(docsById.get(id)?.title$.value ?? ""),
      icon$: () => new LiveData(() => null),
    };
    mocks.services.favoriteService = {
      favoriteList: {
        isFavorite$: () => new LiveData(false),
        toggle: vi.fn(),
      },
    };
    mocks.services.globalContextService = {
      globalContext: {
        docId: { $: new LiveData<string | null>(null) },
      },
    };
    (mocks.services.organizeService as any).folderTree.linkedDocIds$ =
      new LiveData(new Set<string>());

    render(tree());
    expect(screen.queryByTestId("structure-tree-unfiled-group")).toBeNull();

    act(() => {
      templateStates$.next(
        new Map<string, string | undefined>([
          [ordinaryDoc.id, undefined],
          [templateDoc.id, "true"],
          [buildingBlockDoc.id, "true"],
        ]),
      );
    });

    const unfiledGroup = screen.getByTestId("structure-tree-unfiled-group");
    expect(unfiledGroup).not.toBeNull();
    // Unfiled group uses the slashed FolderOffIcon (`M3 3l18 18` diagonal slash).
    const unfiledIconPaths = Array.from(
      unfiledGroup.querySelectorAll("svg path"),
    ).map((path) => path.getAttribute("d"));
    expect(unfiledIconPaths).toContain("M3 3l18 18");
    expect(
      screen.getByTestId("structure-tree-doc-doc-ordinary"),
    ).not.toBeNull();
    expect(screen.queryByTestId("structure-tree-doc-doc-template")).toBeNull();
    expect(screen.queryByTestId("structure-tree-doc-doc-block")).toBeNull();
  });

  test("controlled folders section reports expand/collapse toggles and hides toolbar while collapsed", () => {
    const onExpandedChange = vi.fn();
    const { rerender } = render(
      <MyoxusUIProvider>
        <StructureTreeOrganizeTree
          chrome="folders"
          expanded={false}
          onExpandedChange={onExpandedChange}
        />
      </MyoxusUIProvider>,
    );

    const headingButton = screen.getByRole("button", {
      name: "com.myoxus.sidebar.hierarchy.folders",
    });
    expect(headingButton.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByTestId("sidebar-folders-toolbar")).toBeNull();

    fireEvent.click(headingButton);
    expect(onExpandedChange).toHaveBeenCalledExactlyOnceWith(true);

    rerender(
      <MyoxusUIProvider>
        <StructureTreeOrganizeTree
          chrome="folders"
          expanded
          onExpandedChange={onExpandedChange}
        />
      </MyoxusUIProvider>,
    );

    expect(headingButton.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("sidebar-folders-toolbar")).not.toBeNull();
    fireEvent.click(headingButton);
    expect(onExpandedChange).toHaveBeenLastCalledWith(false);
  });
});

test("description editor exposes its name and instructions to assistive technology", async () => {
  render(
    <MemoryRouter>
      <MyoxusUIProvider>
        <WorkspaceOverview />
      </MyoxusUIProvider>
    </MemoryRouter>,
  );
  fireEvent.click(
    screen.getByRole("button", { name: label + "description.edit" }),
  );
  const input = await screen.findByRole("textbox", {
    name: label + "description.heading",
  });
  expect((input as HTMLTextAreaElement).value).toBe("Description");
  const descriptions = input
    .getAttribute("aria-describedby")!
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent);
  expect(descriptions).toEqual([label + "modal.consequence"]);
  fireEvent.change(input, { target: { value: "a".repeat(2001) } });
  expect(input.getAttribute("aria-invalid")).toBe("true");
  expect(
    input
      .getAttribute("aria-describedby")!
      .split(" ")
      .map((id) => document.getElementById(id)?.textContent),
  ).toContain(label + "modal.limit");
  expect(
    (screen.getByRole("button", { name: "Save" }) as HTMLButtonElement)
      .disabled,
  ).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(state.setDescription).not.toHaveBeenCalled();
});
