import {
  RevisionStateType,
  TemplateSourceType,
  TemplateStatusType,
} from "@myoxus/graphql";
import { describe, expect, test } from "vitest";

import {
  adaptCatalogEntry,
  adaptRevision,
  cssAspectRatioForPresentation,
  extractDiagramRevisionInfo,
  isDiagramCatalogEntry,
  isDiagramTemplateEntry,
  isPresentationCatalogEntry,
  resolveDiagramTemplateEntryCopy,
} from "./format-adapters";

// adaptCatalogEntry

describe("adaptCatalogEntry", () => {
  const raw = {
    id: "tpl-1",
    slug: "weekly-standup",
    title: "Weekly Standup",
    description: "A weekly meeting template",
    category: "work",
    tags: ["team", "sync"],
    kind: "page",
    status: TemplateStatusType.Active,
    source: TemplateSourceType.Bundle,
    minClientVersion: 0,
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-02-01T00:00:00Z",
    archivedAt: null,
  };

  test("falls back to TemplateSourceType.Bundle when source is missing", () => {
    const withoutSource = {
      ...raw,
      source: undefined as unknown as TemplateSourceType,
    };
    const vm = adaptCatalogEntry(withoutSource);
    expect(vm.source).toBe(TemplateSourceType.Bundle);
    expect(vm.kind).toBe("page");
  });

  test("classifies presentations and diagrams strictly from authoritative kind", () => {
    expect(isPresentationCatalogEntry({ kind: "presentation" })).toBe(true);
    expect(
      isPresentationCatalogEntry({ kind: "presentation_template_bundle" }),
    ).toBe(true);
    expect(isPresentationCatalogEntry({ kind: "diagram" })).toBe(false);
    expect(isPresentationCatalogEntry({ kind: "page" })).toBe(false);
    expect(isPresentationCatalogEntry({ kind: null })).toBe(false);

    expect(isDiagramCatalogEntry({ kind: "diagram" })).toBe(true);
    expect(isDiagramTemplateEntry({ kind: "diagram_template_bundle" })).toBe(
      true,
    );
    expect(isDiagramCatalogEntry({ kind: "presentation" })).toBe(false);
    expect(isDiagramCatalogEntry({ kind: "page" })).toBe(false);
    expect(isDiagramCatalogEntry({ kind: null })).toBe(false);
  });

  test("converts presentation aspectRatio labels to CSS aspect-ratio values with slideSize fallback", () => {
    expect(cssAspectRatioForPresentation("4:3")).toBe("4 / 3");
    expect(cssAspectRatioForPresentation("16:10")).toBe("16 / 10");
    expect(
      cssAspectRatioForPresentation("custom", { width: 1200, height: 900 }),
    ).toBe("1200 / 900");
    expect(cssAspectRatioForPresentation(null)).toBe("16 / 9");
  });
});

// adaptRevision & extractDiagramRevisionInfo

describe("extractDiagramRevisionInfo", () => {
  test("extracts Mermaid bundle metadata, optional cover preview, and localized entry copy", () => {
    const rev = adaptRevision({
      id: "rev-diag-1",
      templateId: "tpl-diag-1",
      version: "1.0.0",
      state: RevisionStateType.Published,
      checksum: "sha256-abc",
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
              description: "Standard approval workflow.",
              locales: {
                de: {
                  title: "Freigabeprozess",
                  description: "Standard-Freigabeablauf.",
                },
              },
              tags: ["approval", "workflow"],
              sourcePath: "templates/approval-flow.mmd",
              previewPath: "previews/approval-flow.svg",
            },
            {
              id: "oauth-handshake",
              diagramType: "sequenceDiagram",
              category: "software",
              complexity: "advanced",
              title: "OAuth 2.0 Flow",
              description: "Authorization code exchange with PKCE.",
              tags: ["auth"],
              sourcePath: "templates/oauth-handshake.mmd",
            },
          ],
        },
      },
      releaseNotes: null,
      createdAt: "2026-12-10T00:00:00Z",
      publishedAt: "2026-12-10T01:00:00Z",
      createdBy: null,
    });

    expect(rev.presentation).toBeNull();
    expect(rev.diagram).not.toBeNull();
    expect(rev.diagram?.format).toBe("mermaid");
    expect(rev.diagram?.coverUrl).toBe(
      "/api/templates/revisions/rev-diag-1/preview",
    );
    expect(rev.diagram?.templates).toHaveLength(2);
    expect(rev.diagram?.templates[0]).toMatchObject({
      id: "approval-flow",
      diagramType: "flowchart",
      category: "processes",
      complexity: "starter",
      sourcePath: "templates/approval-flow.mmd",
      previewPath: "previews/approval-flow.svg",
      previewUrl:
        "/api/templates/revisions/rev-diag-1/diagrams/approval-flow/preview",
    });
    expect(rev.diagram?.templates[1]?.previewUrl).toBeNull();

    expect(
      resolveDiagramTemplateEntryCopy(rev.diagram!.templates[0]!, "de-DE"),
    ).toEqual({
      title: "Freigabeprozess",
      description: "Standard-Freigabeablauf.",
    });
    expect(
      resolveDiagramTemplateEntryCopy(rev.diagram!.templates[0]!, "fr"),
    ).toEqual({
      title: "Approval Flow",
      description: "Standard approval workflow.",
    });
  });

  test("leaves coverUrl null when a BPMN diagram bundle omits optional cover previews", () => {
    const info = extractDiagramRevisionInfo({
      id: "rev-bpmn-1",
      kind: "diagram_template_bundle",
      coverUrl: null,
      manifest: {
        kind: "diagram",
        diagram: {
          format: "bpmn",
          templates: [
            {
              id: "invoice-approval",
              diagramType: "bpmn",
              category: "processes",
              complexity: "starter",
              title: "Invoice Approval",
              description: "BPMN 2.0 approval flow.",
              sourcePath: "templates/invoice-approval.bpmn",
            },
          ],
        },
      },
    });

    expect(info).not.toBeNull();
    expect(info?.format).toBe("bpmn");
    expect(info?.coverUrl).toBeNull();
    expect(info?.templates[0]?.previewUrl).toBeNull();
  });

  test("returns null for non-diagram revisions or invalid diagram format", () => {
    expect(
      extractDiagramRevisionInfo({
        id: "rev-page",
        kind: "page",
        manifest: { kind: "page" },
      }),
    ).toBeNull();
    expect(
      extractDiagramRevisionInfo({
        id: "rev-bad",
        kind: "diagram",
        manifest: { kind: "diagram", diagram: { format: "unknown" } },
      }),
    ).toBeNull();
  });
});
