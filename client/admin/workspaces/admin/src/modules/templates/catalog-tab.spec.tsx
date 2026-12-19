import type { ReactElement } from "react";
/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { getOrCreateI18n } from "@myoxus/i18n";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const mockQueryState: {
  entries: any[];
  totalCount: number;
  error?: Error;
  isLoading: boolean;
} = {
  entries: [],
  totalCount: 0,
  isLoading: false,
};
const catalogRequest = vi.hoisted(() => vi.fn());
const catalogMutate = vi.hoisted(() => vi.fn());
const sourceMutate = vi.hoisted(() => vi.fn());
const sourceQueryState: { error?: Error } = {};
const mockRevisionsState: { revisions: any[] } = { revisions: [] };

vi.mock("./api", () => ({
  archiveTemplate: vi.fn(),
  disableTemplate: vi.fn(),
  enableTemplate: vi.fn(),
  useTemplateCatalogQuery: (variables: unknown) => {
    catalogRequest(variables);
    return {
      ...mockQueryState,
      mutate: catalogMutate,
    };
  },
  useTemplateRevisionsQuery: () => ({
    revisions: mockRevisionsState.revisions,
    isLoading: false,
    error: undefined,
  }),
  useTemplateRegistryRevalidate: () => ({
    revalidateCatalog: vi.fn(),
  }),
  useWorkspaceTemplateSourcesQuery: (workspaceId: string) => ({
    sources: [
      {
        // Native external keys are scoped to a workspace and may be equal.
        docId: "shared-source-key",
        title: workspaceId === "alpha" ? "Alpha source" : "Beta source",
        documentRevision: 7,
        metadataRevision: 2,
        category: null,
      },
    ],
    nextOffset: null,
    data: {},
    error: sourceQueryState.error,
    isLoading: false,
    isValidating: false,
    mutate: sourceMutate,
  }),
}));

vi.mock("../../components/domain-pickers", () => ({
  WorkspacePicker: ({
    value,
    onChange,
    label,
  }: {
    value: string | null;
    onChange: (value: string | null) => void;
    label: string;
  }) => (
    <input
      aria-label={label}
      value={value ?? ""}
      onChange={(event) => onChange(event.currentTarget.value || null)}
    />
  ),
}));

import { CatalogTab } from "./catalog-tab";

function renderWithFacade(ui: ReactElement) {
  return render(<MyoxusUIProvider env="test">{ui}</MyoxusUIProvider>);
}

describe("CatalogTab", () => {
  beforeEach(() => {
    // This file's legacy t(key) fixture also serves the Facade Modal's
    // generated close method; keep the real translated value for both APIs.
    const { t } = getOrCreateI18n();
    Object.assign(t, {
      "com.myoxus.peek-view-controls.close": () =>
        t("com.myoxus.peek-view-controls.close"),
    });
    catalogRequest.mockClear();
    catalogMutate.mockClear();
    sourceMutate.mockClear();
    sourceQueryState.error = undefined;
    mockRevisionsState.revisions = [];
    mockQueryState.error = undefined;
    mockQueryState.isLoading = false;
    mockQueryState.entries = [
      {
        id: "tpl-1",
        slug: "weekly-standup",
        title: "Weekly Standup",
        category: "work",
        status: "Active",
        source: "Bundle",
        tags: ["team"],
      },
    ];
    mockQueryState.totalCount = 1;
  });

  afterEach(() => {
    cleanup();
  });

  test("clears workspace-local source selections on workspace changes and lost access", async () => {
    const user = userEvent.setup();
    const view = renderWithFacade(<CatalogTab />);
    await user.click(
      screen.getByRole("button", { name: "Export from workspace…" }),
    );
    const workspace = screen.getByRole("textbox", { name: "Workspace" });
    fireEvent.change(workspace, { target: { value: "alpha" } });
    await user.click(screen.getByRole("button", { name: "Alpha source" }));
    expect(
      screen
        .getByRole("button", { name: "Alpha source" })
        .getAttribute("aria-pressed"),
    ).toBe("true");

    fireEvent.change(workspace, { target: { value: "beta" } });
    expect(screen.queryByRole("button", { name: "Alpha source" })).toBeNull();
    const beta = screen.getByRole("button", { name: "Beta source" });
    expect(beta.getAttribute("aria-pressed")).toBe("false");
    await user.click(beta);
    sourceQueryState.error = new Error("Access denied");
    view.rerender(
      <MyoxusUIProvider env="test">
        <CatalogTab />
      </MyoxusUIProvider>,
    );
    expect(screen.queryByRole("button", { name: "Beta source" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(sourceMutate).toHaveBeenCalledWith(undefined, {
      throwOnError: false,
    });
    sourceQueryState.error = undefined;
    view.rerender(
      <MyoxusUIProvider env="test">
        <CatalogTab />
      </MyoxusUIProvider>,
    );
    expect(
      screen
        .getByRole("button", { name: "Beta source" })
        .getAttribute("aria-pressed"),
    ).toBe("false");
  });

  test("hides builtin raw slugs from the localized catalog table", () => {
    mockQueryState.entries = [
      {
        id: "tpl-builtin",
        slug: "business-daily",
        title: "Business Daily",
        description: "Daily business planning with priorities and follow-ups",
        category: "journal-daily",
        status: "Active",
        source: "Builtin",
        tags: ["daily", "planning", "business"],
      },
    ];
    mockQueryState.totalCount = 1;

    const { container } = renderWithFacade(<CatalogTab />);

    const list = container.querySelector(
      '[data-testid="templates-catalog-table"]',
    );
    expect(list?.textContent).toContain("Daily Plan");
    expect(list?.textContent).toContain(
      "Plan the day before the day plans you.",
    );
    expect(list?.textContent).not.toContain("business-daily");
    expect(list?.textContent).not.toContain("Business Daily");
  });

  test("combines native source and category filters and resets an empty result", async () => {
    const user = userEvent.setup();
    mockQueryState.entries.push({
      id: "tpl-2",
      slug: "notes",
      title: "Notes",
      category: "notes",
      status: "Active",
      source: "Builtin",
      tags: [],
    });
    mockQueryState.totalCount = 2;
    renderWithFacade(<CatalogTab />);

    await user.click(
      screen.getByRole("combobox", { name: "Filter templates" }),
    );
    await user.click(await screen.findByRole("option", { name: "Built-in" }));
    expect(screen.getByTestId("templates-catalog-table").textContent).toContain(
      "Notes",
    );
    expect(
      screen.getByTestId("templates-catalog-table").textContent,
    ).not.toContain("Weekly Standup");

    await user.click(screen.getByRole("combobox", { name: "Category" }));
    await user.click(await screen.findByRole("option", { name: /^work$/ }));
    expect(screen.queryByTestId("templates-catalog-table")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(screen.getByTestId("templates-catalog-table").textContent).toContain(
      "Weekly Standup",
    );
    expect(screen.getByTestId("templates-catalog-table").textContent).toContain(
      "Notes",
    );
    expect(
      (screen.getByRole("combobox", { name: "Category" }) as HTMLInputElement)
        .value,
    ).toBe("All Categories");
  });

  test("searches tags and resets an unmatched search", () => {
    renderWithFacade(<CatalogTab />);
    const search = screen.getByRole("textbox", { name: "Search this page" });
    fireEvent.change(search, { target: { value: "team" } });
    expect(
      screen.getByRole("button", { name: "Weekly Standup" }).textContent,
    ).toBe("Weekly Standup");
    fireEvent.change(search, { target: { value: "unmatched" } });
    expect(screen.queryByTestId("templates-catalog-table")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Clear filters" }));
    expect((search as HTMLInputElement).value).toBe("");
    expect(
      screen.getByRole("button", { name: "Weekly Standup" }).textContent,
    ).toBe("Weekly Standup");
  });

  test("requests the next bounded catalog page and clears page-local search", () => {
    mockQueryState.totalCount = 51;
    renderWithFacade(<CatalogTab />);
    const search = screen.getByRole("textbox", { name: "Search this page" });
    fireEvent.change(search, { target: { value: "team" } });
    fireEvent.click(screen.getByRole("button", { name: "2" }));
    expect(catalogRequest).toHaveBeenLastCalledWith({ skip: 50, take: 50 });
    expect((search as HTMLInputElement).value).toBe("");
  });

  test("filters presentations by template type and renders WebP previews in detail drawer", async () => {
    const user = userEvent.setup();
    mockQueryState.entries.push({
      id: "tpl-pres",
      slug: "myoxus-clean-16x9",
      title: "Myoxus Clean 16:9",
      description: "Clean widescreen presentation template",
      category: "presentations",
      kind: "presentation",
      status: "Active",
      source: "Bundle",
      tags: ["presentation", "16:9"],
      minClientVersion: 1,
      createdAt: "2026-12-01T10:00:00Z",
      updatedAt: "2026-12-01T10:00:00Z",
      archivedAt: null,
    });
    mockQueryState.totalCount = 2;
    mockRevisionsState.revisions = [
      {
        id: "rev-clean-draft",
        templateId: "tpl-pres",
        version: "1.1.0",
        state: "Draft",
        checksum: "draft123",
        kind: "presentation",
        coverUrl: "/api/templates/revisions/rev-clean-draft/preview",
        manifest: {
          kind: "presentation",
          presentation: {
            aspect_ratio: "16:9",
            layouts: [{ id: "draft", role: "custom", title: "Draft Layout" }],
          },
        },
        releaseNotes: null,
        createdAt: "2026-12-02T10:00:00Z",
        publishedAt: null,
        createdBy: null,
      },
      {
        id: "rev-clean-1",
        templateId: "tpl-pres",
        version: "1.0.0",
        state: "Published",
        checksum: "abc123",
        kind: "presentation",
        coverUrl: "/api/templates/revisions/rev-clean-1/preview",
        manifest: {
          kind: "presentation",
          presentation: {
            aspect_ratio: "16:9",
            layouts: [
              { id: "title", role: "title", title: "Title Slide" },
              { id: "content", role: "content", title: "Content Slide" },
            ],
          },
        },
        releaseNotes: null,
        createdAt: "2026-12-01T10:00:00Z",
        publishedAt: "2026-12-01T10:00:00Z",
        createdBy: null,
      },
    ];

    renderWithFacade(<CatalogTab />);

    expect(screen.getByTestId("templates-catalog-table").textContent).toContain(
      "Presentation",
    );

    await user.click(screen.getByRole("combobox", { name: "Template type" }));
    await user.click(
      await screen.findByRole("option", { name: "Presentations" }),
    );
    expect(catalogRequest).toHaveBeenLastCalledWith({
      skip: 0,
      take: 50,
      kind: "presentation",
    });
    expect(screen.getByTestId("templates-catalog-table").textContent).toContain(
      "Myoxus Clean 16:9",
    );
    expect(
      screen.getByTestId("templates-catalog-table").textContent,
    ).not.toContain("Weekly Standup");

    await user.click(screen.getByRole("button", { name: "Myoxus Clean 16:9" }));
    const preview = await screen.findByTestId(
      "template-detail-presentation-preview",
    );
    expect(preview).not.toBeNull();
    expect(preview.textContent).toContain("Title slide");
    expect(preview.textContent).toContain("Content");
    const coverImg = screen.getByAltText(
      "Myoxus Clean 16:9",
    ) as HTMLImageElement;
    expect(coverImg.getAttribute("src")).toBe(
      "/api/templates/revisions/rev-clean-1/preview",
    );
    const layoutImg = screen.getByAltText("Title Slide") as HTMLImageElement;
    expect(layoutImg.getAttribute("src")).toBe(
      "/api/templates/revisions/rev-clean-1/layouts/title/preview",
    );
  });

  test("filters diagrams by template type, excludes them from documents, and renders grouped diagram details in drawer", async () => {
    const user = userEvent.setup();
    mockQueryState.entries.push({
      id: "tpl-diag",
      slug: "myoxus-mermaid-templates",
      title: "Myoxus Mermaid Templates",
      description: "Curated Mermaid diagram bundle",
      category: "diagrams",
      kind: "diagram",
      status: "Active",
      source: "Bundle",
      tags: ["mermaid", "diagrams"],
      minClientVersion: 1,
      createdAt: "2026-12-10T10:00:00Z",
      updatedAt: "2026-12-10T10:00:00Z",
      archivedAt: null,
    });
    mockQueryState.totalCount = 2;
    mockRevisionsState.revisions = [
      {
        id: "rev-diag-draft",
        templateId: "tpl-diag",
        version: "1.1.0",
        state: "Draft",
        checksum: "draft-diag",
        kind: "diagram",
        coverUrl: null,
        manifest: {
          kind: "diagram",
          diagram: {
            format: "mermaid",
            templates: [
              {
                id: "draft-only",
                diagramType: "mindmap",
                category: "planning",
                complexity: "starter",
                title: "Draft Mindmap",
                description: "Should not appear when published revision exists",
                sourcePath: "templates/draft-only.mmd",
              },
            ],
          },
        },
        releaseNotes: null,
        createdAt: "2026-12-11T10:00:00Z",
        publishedAt: null,
        createdBy: null,
      },
      {
        id: "rev-diag-1",
        templateId: "tpl-diag",
        version: "1.0.0",
        state: "Published",
        checksum: "pub-diag",
        kind: "diagram",
        coverUrl: "/api/templates/revisions/rev-diag-1/preview",
        manifest: {
          kind: "diagram",
          preview_path: "previews/cover.svg",
          diagram: {
            format: "mermaid",
            templates: [
              {
                id: "approval-flow",
                diagramType: "flowchart",
                category: "processes",
                complexity: "starter",
                title: "Approval Flow",
                description: "Clean single-decision approval workflow.",
                sourcePath: "templates/approval-flow.mmd",
                previewPath: "previews/approval-flow.svg",
              },
              {
                id: "api-auth-seq",
                diagramType: "sequenceDiagram",
                category: "software",
                complexity: "advanced",
                title: "API Auth Sequence",
                description: "Token issuance and refresh sequence.",
                sourcePath: "templates/api-auth-seq.mmd",
              },
            ],
          },
        },
        releaseNotes: null,
        createdAt: "2026-12-10T10:00:00Z",
        publishedAt: "2026-12-10T10:00:00Z",
        createdBy: null,
      },
    ];

    renderWithFacade(<CatalogTab />);

    expect(screen.getByTestId("templates-catalog-table").textContent).toContain(
      "Diagram",
    );

    // Documents filter must exclude diagram bundles
    await user.click(screen.getByRole("combobox", { name: "Template type" }));
    await user.click(await screen.findByRole("option", { name: "Documents" }));
    expect(catalogRequest).toHaveBeenLastCalledWith({
      skip: 0,
      take: 50,
      kind: "document",
    });
    expect(screen.getByTestId("templates-catalog-table").textContent).toContain(
      "Weekly Standup",
    );
    expect(
      screen.getByTestId("templates-catalog-table").textContent,
    ).not.toContain("Myoxus Mermaid Templates");

    // Diagrams filter selects only diagram bundles
    await user.click(screen.getByRole("combobox", { name: "Template type" }));
    await user.click(await screen.findByRole("option", { name: "Diagrams" }));
    expect(catalogRequest).toHaveBeenLastCalledWith({
      skip: 0,
      take: 50,
      kind: "diagram",
    });
    expect(screen.getByTestId("templates-catalog-table").textContent).toContain(
      "Myoxus Mermaid Templates",
    );
    expect(
      screen.getByTestId("templates-catalog-table").textContent,
    ).not.toContain("Weekly Standup");

    // Detail drawer renders published diagram bundle metadata, grouped entries, and graceful cover error fallback
    await user.click(
      screen.getByRole("button", { name: "Myoxus Mermaid Templates" }),
    );
    const diagramSection = await screen.findByTestId(
      "template-detail-diagram-preview",
    );
    expect(diagramSection.textContent).toContain("Mermaid");
    expect(diagramSection.textContent).toContain(
      "Contained diagram templates (2)",
    );
    expect(diagramSection.textContent).not.toContain("Draft Mindmap");

    const flowGroup = screen.getByTestId(
      "template-detail-diagram-group-flowchart",
    );
    expect(flowGroup.textContent).toContain("Flowchart");
    expect(flowGroup.textContent).toContain("Approval Flow");
    expect(flowGroup.textContent).toContain("Starter");
    expect(flowGroup.textContent).toContain("Processes");
    const flowThumb = screen.getByAltText("Approval Flow") as HTMLImageElement;
    expect(flowThumb.getAttribute("src")).toBe(
      "/api/templates/revisions/rev-diag-1/diagrams/approval-flow/preview",
    );
    fireEvent.error(flowThumb);
    expect(screen.queryByAltText("Approval Flow")).toBeNull();

    const seqGroup = screen.getByTestId(
      "template-detail-diagram-group-sequenceDiagram",
    );
    expect(seqGroup.textContent).toContain("Sequence");
    expect(seqGroup.textContent).toContain("API Auth Sequence");
    expect(seqGroup.textContent).toContain("Advanced");
    expect(seqGroup.textContent).toContain("Software");
    expect(seqGroup.querySelector("img")).toBeNull();

    const coverImg = screen.getByAltText(
      "Myoxus Mermaid Templates",
    ) as HTMLImageElement;
    expect(coverImg.getAttribute("src")).toBe(
      "/api/templates/revisions/rev-diag-1/preview",
    );
    fireEvent.error(coverImg);
    expect(screen.queryByAltText("Myoxus Mermaid Templates")).toBeNull();
  });
});
