import type { ReactElement } from "react";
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

const mockRevalidate = vi.fn().mockResolvedValue(undefined);
const mockRevalidateRevisions = vi.fn().mockResolvedValue(undefined);
const mockRevalidateJobs = vi.fn().mockResolvedValue(undefined);
const mockImportTemplateBundle = vi.fn();
const notifyMock = vi.hoisted(() => ({
  error: vi.fn(),
  success: vi.fn(),
  warning: vi.fn(),
}));

vi.mock("./api", () => ({
  importTemplateBundle: (...args: any[]) => mockImportTemplateBundle(...args),
  useTemplateRegistryRevalidate: () => ({
    revalidateCatalog: mockRevalidate,
    revalidateRevisions: mockRevalidateRevisions,
    revalidateJobs: mockRevalidateJobs,
  }),
}));

vi.mock("@myoxus/ui-facade", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  return { ...actual, notify: notifyMock };
});

import { ImportTab } from "./import-tab";

function renderWithFacade(ui: ReactElement) {
  return render(<MyoxusUIProvider env="test">{ui}</MyoxusUIProvider>);
}

describe("ImportTab", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockImportTemplateBundle.mockReset();
    mockRevalidate.mockReset();
    mockRevalidate.mockResolvedValue(undefined);
    mockRevalidateRevisions.mockReset();
    mockRevalidateRevisions.mockResolvedValue(undefined);
    mockRevalidateJobs.mockReset();
    mockRevalidateJobs.mockResolvedValue(undefined);
  });

  afterEach(() => {
    cleanup();
  });

  test("renders structured import errors parsed from GraphQL-style nested payloads", async () => {
    const error = new Error("Bundle validation failed");
    Object.assign(error, {
      extensions: {
        data: JSON.stringify({
          errors: [
            {
              error_code: "BUNDLE_MISSING_FILE",
              path: "manifest.json",
              human_message: "manifest.json is required",
            },
          ],
        }),
      },
    });
    mockImportTemplateBundle.mockRejectedValue(error);

    const { container } = renderWithFacade(<ImportTab />);
    const input = container.querySelector(
      'input[type="file"]',
    ) as HTMLInputElement;
    const file = new File(["zip-content"], "broken-bundle.zip", {
      type: "application/zip",
    });

    fireEvent.change(input, { target: { files: [file] } });
    fireEvent.click(screen.getByText("Upload & Validate"));

    await waitFor(() => {
      expect(mockImportTemplateBundle).toHaveBeenCalledWith(file);
      expect(screen.getByText("Import Failed")).toBeTruthy();
      expect(screen.getByText("Bundle validation failed")).toBeTruthy();
      expect(screen.getByText("manifest.json is required")).toBeTruthy();
      expect(screen.getByText("BUNDLE_MISSING_FILE")).toBeTruthy();
      expect(screen.getAllByText("manifest.json").length).toBeGreaterThan(0);
      expect(notifyMock.error).toHaveBeenCalledWith({
        title: "Import failed: Bundle validation failed",
      });
    });
  });

  test("renders legacy detected snapshot format as Myoxus operator copy", async () => {
    mockImportTemplateBundle.mockResolvedValue({
      admin: {
        importTemplate: {
          entry: { id: "tpl-1", title: "Imported", slug: "imported" },
          revision: { id: "rev-1", version: "1.0.0", state: "VALIDATED" },
          detectedFormat: "upstream_snapshot_zip",
          normalized: true,
          ignoredEntriesCount: 0,
          warnings: [],
        },
      },
    });

    const { container } = renderWithFacade(<ImportTab />);
    const input = container.querySelector(
      'input[type="file"]',
    ) as HTMLInputElement;
    const file = new File(["zip-content"], "snapshot-export.zip", {
      type: "application/zip",
    });

    fireEvent.change(input, { target: { files: [file] } });
    fireEvent.click(screen.getByText("Upload & Validate"));

    await waitFor(() => {
      expect(mockImportTemplateBundle).toHaveBeenCalledWith(file);
      expect(
        screen.getAllByText("Snapshot export ZIP without manifest").length,
      ).toBeGreaterThan(0);
      expect(screen.queryByText("upstream_snapshot_zip")).toBeNull();
    });
  });

  test("partial package persistence shows its real children and permits a complete retry", async () => {
    const documents = Array.from({ length: 5 }, (_, index) => ({
      entry: {
        id: `guide-${index}`,
        slug: `guide-${index}`,
        title: `Retained guide ${index}`,
      },
      revision: {
        id: `revision-${index}`,
        version: "1.0.0",
        state: "Published",
      },
    }));
    const result = {
      entry: null,
      revision: null,
      package: { package_id: "myoxus-onboarding", version: "1.0.0" },
      warnings: [],
      detectedFormat: "onboarding_package",
    };
    mockImportTemplateBundle.mockResolvedValueOnce({
      admin: {
        importTemplate: {
          ...result,
          documents: documents.slice(0, 2),
          error: "Storage unavailable",
        },
      },
    });
    const { container } = renderWithFacade(<ImportTab />);
    const file = new File(["package"], "onboarding.zip");
    fireEvent.change(container.querySelector('input[type="file"]')!, {
      target: { files: [file] },
    });
    fireEvent.click(screen.getByRole("button", { name: "Upload & Validate" }));
    await waitFor(() => expect(screen.getAllByRole("row")).toHaveLength(3));
    expect(screen.getByText("Storage unavailable").textContent).toBe(
      "Storage unavailable",
    );
    expect(screen.getByText("Guide package:").textContent).toBe(
      "Guide package:",
    );
    expect(screen.queryByText("Import Successful")).toBeNull();
    expect(notifyMock.success).not.toHaveBeenCalled();
    expect(notifyMock.error).toHaveBeenCalled();
    mockImportTemplateBundle.mockResolvedValueOnce({
      admin: { importTemplate: { ...result, documents, error: null } },
    });
    fireEvent.click(screen.getByRole("button", { name: "Upload & Validate" }));
    await waitFor(() => expect(screen.getAllByRole("row")).toHaveLength(6));
    expect(mockImportTemplateBundle).toHaveBeenNthCalledWith(2, file);
    expect(screen.queryByText("Storage unavailable")).toBeNull();
    expect(notifyMock.success).toHaveBeenCalledWith({
      title: "Imported 5 guides",
    });
  });

  test("accepts .potx uploads and renders authenticated WebP cover and detected slide layouts", async () => {
    mockImportTemplateBundle.mockResolvedValue({
      admin: {
        importTemplate: {
          entry: {
            id: "tpl-pres-1",
            slug: "corporate-deck",
            title: "Corporate Deck",
          },
          revision: {
            id: "rev-pres-1",
            version: "1.0.0",
            state: "VALIDATED",
            kind: "presentation",
            coverUrl: "/api/templates/revisions/rev-pres-1/preview",
            manifest: {
              kind: "presentation",
              presentation: {
                aspect_ratio: "16:9",
                layouts: [
                  {
                    id: "title",
                    role: "title",
                    title: "Title Slide",
                    preview_path: "previews/title.webp",
                  },
                  {
                    id: "content",
                    role: "content",
                    title: "Content Slide",
                    preview_path: "previews/content.webp",
                  },
                ],
              },
            },
          },
          detectedFormat: "potx_presentation_template",
          normalized: true,
          ignoredEntriesCount: 0,
          warnings: [],
        },
      },
    });

    const { container } = renderWithFacade(<ImportTab />);
    const input = container.querySelector(
      'input[type="file"]',
    ) as HTMLInputElement;
    expect(input.getAttribute("accept")).toContain(".potx");

    const file = new File(["potx-bytes"], "corporate-deck.potx", {
      type: "application/vnd.openxmlformats-officedocument.presentationml.template",
    });
    fireEvent.change(input, { target: { files: [file] } });
    fireEvent.click(screen.getByRole("button", { name: "Upload & Validate" }));

    await waitFor(() => {
      expect(mockImportTemplateBundle).toHaveBeenCalledWith(file);
      expect(
        screen.getByTestId("templates-import-presentation-preview"),
      ).not.toBeNull();
    });
    expect(
      screen.getByText("PowerPoint presentation template (.potx / .pptx)"),
    ).not.toBeNull();
    expect(screen.getByText("Detected slide layouts (2)")).not.toBeNull();
    const coverImg = screen.getByAltText("Corporate Deck") as HTMLImageElement;
    expect(coverImg.getAttribute("src")).toBe(
      "/api/templates/revisions/rev-pres-1/preview",
    );
    const titleLayoutImg = screen.getByAltText(
      "Title Slide",
    ) as HTMLImageElement;
    expect(titleLayoutImg.getAttribute("src")).toBe(
      "/api/templates/revisions/rev-pres-1/layouts/title/preview",
    );
    expect(
      screen.getByTestId("templates-import-layout-content"),
    ).not.toBeNull();
  });

  test("accepts .zip diagram template bundles and renders format and contained templates without spurious cover image", async () => {
    mockImportTemplateBundle.mockResolvedValue({
      admin: {
        importTemplate: {
          entry: {
            id: "tpl-diag-1",
            slug: "org-mermaid-pack",
            title: "Org Mermaid Pack",
          },
          revision: {
            id: "rev-diag-1",
            version: "1.0.0",
            state: "VALIDATED",
            kind: "diagram",
            coverUrl: null,
            manifest: {
              kind: "diagram",
              diagram: {
                format: "mermaid",
                templates: [
                  {
                    id: "release-pipeline",
                    diagramType: "flowchart",
                    category: "processes",
                    complexity: "starter",
                    title: "Release Pipeline",
                    description: "Build, review, and deploy stages.",
                    sourcePath: "templates/release-pipeline.mmd",
                  },
                  {
                    id: "service-mesh",
                    diagramType: "sequenceDiagram",
                    category: "software",
                    complexity: "advanced",
                    title: "Service Mesh Auth",
                    description: "mTLS token exchange across gateways.",
                    sourcePath: "templates/service-mesh.mmd",
                  },
                ],
              },
            },
          },
          detectedFormat: "diagram_template_bundle",
          normalized: false,
          ignoredEntriesCount: 0,
          warnings: [],
        },
      },
    });

    const { container } = renderWithFacade(<ImportTab />);
    expect(screen.getByText("Diagram template bundle (.zip)")).not.toBeNull();
    expect(
      screen.getByText(
        "Expected ZIP entries: manifest.json (kind: diagram) and templates/*.mmd or templates/*.bpmn. Optional: previews/*.svg.",
      ),
    ).not.toBeNull();

    const input = container.querySelector(
      'input[type="file"]',
    ) as HTMLInputElement;
    const file = new File(["zip-bytes"], "org-mermaid-pack.zip", {
      type: "application/zip",
    });
    fireEvent.change(input, { target: { files: [file] } });
    fireEvent.click(screen.getByRole("button", { name: "Upload & Validate" }));

    await waitFor(() => {
      expect(mockImportTemplateBundle).toHaveBeenCalledWith(file);
      expect(
        screen.getByTestId("templates-import-diagram-preview"),
      ).not.toBeNull();
    });
    expect(
      screen.getAllByText("Diagram template bundle (.zip)").length,
    ).toBeGreaterThanOrEqual(2);
    expect(screen.getByText("Contained diagram templates (2)")).not.toBeNull();
    expect(screen.getByText("Mermaid")).not.toBeNull();
    expect(
      screen.getByTestId("templates-import-diagram-release-pipeline"),
    ).not.toBeNull();
    expect(
      screen.getByTestId("templates-import-diagram-service-mesh"),
    ).not.toBeNull();
    expect(screen.getByText("Starter")).not.toBeNull();
    expect(screen.getByText("Advanced")).not.toBeNull();
    expect(
      screen
        .getByTestId("templates-import-diagram-preview")
        .querySelector("img"),
    ).toBeNull();
  });

  test("renders per-template SVG thumbnails for imported diagram bundles and hides broken thumbnails on error", async () => {
    mockImportTemplateBundle.mockResolvedValue({
      admin: {
        importTemplate: {
          entry: {
            id: "tpl-diag-2",
            slug: "org-mermaid-previews",
            title: "Org Mermaid Previews",
          },
          revision: {
            id: "rev-diag-2",
            version: "1.0.0",
            state: "VALIDATED",
            kind: "diagram",
            coverUrl: null,
            manifest: {
              kind: "diagram",
              diagram: {
                format: "mermaid",
                templates: [
                  {
                    id: "release-pipeline",
                    diagramType: "flowchart",
                    category: "processes",
                    complexity: "starter",
                    title: "Release Pipeline",
                    description: "Build, review, and deploy stages.",
                    sourcePath: "templates/release-pipeline.mmd",
                    previewPath: "previews/release-pipeline.svg",
                  },
                ],
              },
            },
          },
          detectedFormat: "diagram_template_bundle",
          normalized: false,
          ignoredEntriesCount: 0,
          warnings: [],
        },
      },
    });

    const { container } = renderWithFacade(<ImportTab />);
    const input = container.querySelector(
      'input[type="file"]',
    ) as HTMLInputElement;
    const file = new File(["zip-bytes"], "org-mermaid-previews.zip", {
      type: "application/zip",
    });
    fireEvent.change(input, { target: { files: [file] } });
    fireEvent.click(screen.getByRole("button", { name: "Upload & Validate" }));

    const thumb = (await screen.findByAltText(
      "Release Pipeline",
    )) as HTMLImageElement;
    expect(thumb.getAttribute("src")).toBe(
      "/api/templates/revisions/rev-diag-2/diagrams/release-pipeline/preview",
    );

    fireEvent.error(thumb);
    expect(screen.queryByAltText("Release Pipeline")).toBeNull();
  });

  test("rejects unsupported file extensions before uploading", () => {
    const { container } = renderWithFacade(<ImportTab />);
    const input = container.querySelector(
      'input[type="file"]',
    ) as HTMLInputElement;
    const file = new File(["doc"], "notes.docx");
    fireEvent.change(input, { target: { files: [file] } });

    expect(
      screen.getByText("Only .zip, .potx, or .pptx files can be imported."),
    ).not.toBeNull();
    expect(mockImportTemplateBundle).not.toHaveBeenCalled();
  });
});
