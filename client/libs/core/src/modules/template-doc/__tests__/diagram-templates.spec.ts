// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import {
  DiagramTemplateComplexityGql,
  DiagramTemplateFormatGql,
} from "@myoxus/graphql";
import { afterEach, describe, expect, test, vi } from "vitest";

import { FetchService, GraphQLService } from "../../server";
import {
  clearDiagramTemplateSourceCache,
  normalizeDiagramTemplateType,
  TemplateDocService,
} from "../services/template-doc";

function createServiceFixture({
  workspaceId = "ws-1",
  flavour = "cloud",
  baseUrl = "https://myoxus.example.test",
  serverId = "srv-1",
  gql = vi.fn(),
  fetchImpl = vi.fn(),
}: {
  workspaceId?: string;
  flavour?: string;
  baseUrl?: string;
  serverId?: string;
  gql?: ReturnType<typeof vi.fn>;
  fetchImpl?: ReturnType<typeof vi.fn>;
} = {}) {
  const service = Object.create(
    TemplateDocService.prototype,
  ) as TemplateDocService & Record<string, unknown>;
  Object.assign(service, {
    workspaceService: { workspace: { id: workspaceId, flavour } },
    workspaceServerService: {
      server: {
        id: serverId,
        baseUrl,
        scope: {
          get: (token: unknown) => {
            if (token === GraphQLService) return { gql };
            if (token === FetchService) return { fetch: fetchImpl };
            return undefined;
          },
        },
      },
    },
    defaultServerService: { server: null },
  });
  return { service, gql, fetchImpl };
}

afterEach(() => {
  clearDiagramTemplateSourceCache();
  vi.restoreAllMocks();
});

describe("normalizeDiagramTemplateType", () => {
  test("normalizes legacy Mermaid diagram type aliases safely", () => {
    expect(normalizeDiagramTemplateType("flowchart-elk")).toBe("flowchart");
    expect(normalizeDiagramTemplateType("  FLOWCHART-ELK  ")).toBe("flowchart");
    expect(normalizeDiagramTemplateType("stateDiagram")).toBe(
      "stateDiagram-v2",
    );
    expect(normalizeDiagramTemplateType("  StateDiagram  ")).toBe(
      "stateDiagram-v2",
    );
    expect(normalizeDiagramTemplateType("classDiagram-v2")).toBe(
      "classDiagram",
    );
    expect(normalizeDiagramTemplateType("CLASSDIAGRAM-V2")).toBe(
      "classDiagram",
    );
    expect(normalizeDiagramTemplateType("sequenceDiagram")).toBe(
      "sequenceDiagram",
    );
    expect(normalizeDiagramTemplateType("bpmn")).toBe("bpmn");
    expect(normalizeDiagramTemplateType("   ")).toBe("");
  });
});

describe("TemplateDocService diagram template methods", () => {
  test("listDiagramTemplates returns [] immediately in local workspaces", async () => {
    const { service, gql } = createServiceFixture({ flavour: "local" });
    await expect(
      service.listDiagramTemplates({
        locale: "de",
        format: "mermaid",
        diagramType: "flowchart-elk",
      }),
    ).resolves.toEqual([]);
    expect(gql).not.toHaveBeenCalled();
  });

  test("listDiagramTemplates maps enums, normalizes diagramType, and resolves URLs", async () => {
    const gql = vi.fn(async () => ({
      workspace: {
        diagramTemplates: [
          {
            templateId: "bundle-mermaid-1",
            slug: "starter-mermaid",
            revisionId: "rev-1",
            version: "1.0.0",
            title: "Starter Mermaid",
            description: "Built-in starter pack",
            format: DiagramTemplateFormatGql.Mermaid,
            coverUrl: "/api/templates/revisions/rev-1/cover?workspace_id=ws-1",
            updatedAt: "2026-11-12T10:00:00Z",
            templates: [
              {
                id: "fc-basic",
                diagramType: "flowchart-elk",
                category: "processes",
                complexity: DiagramTemplateComplexityGql.Starter,
                title: "Basic Flow",
                description: "A simple workflow.",
                tags: ["flow", "starter"],
                sourceUrl:
                  "/api/templates/revisions/rev-1/diagrams/fc-basic/source?workspace_id=ws-1",
                previewUrl:
                  "/api/templates/revisions/rev-1/diagrams/fc-basic/preview?workspace_id=ws-1",
              },
              {
                id: "fc-advanced",
                diagramType: "flowchart",
                category: "software",
                complexity: DiagramTemplateComplexityGql.Advanced,
                title: "Complex Pipeline",
                description: "Multi-stage deployment flow.",
                tags: ["ci"],
                sourceUrl:
                  "/api/templates/revisions/rev-1/diagrams/fc-advanced/source?workspace_id=ws-1",
                previewUrl: null,
              },
            ],
          },
        ],
      },
    }));

    const { service } = createServiceFixture({ gql });
    const bundles = await service.listDiagramTemplates({
      locale: "de",
      format: "mermaid",
      diagramType: "flowchart-elk",
    });

    expect(gql).toHaveBeenCalledWith(
      expect.objectContaining({
        variables: {
          workspaceId: "ws-1",
          locale: "de",
          format: DiagramTemplateFormatGql.Mermaid,
          diagramType: "flowchart",
        },
      }),
    );

    expect(bundles).toHaveLength(1);
    const [bundle] = bundles;
    expect(bundle.format).toBe("mermaid");
    expect(bundle.coverUrl).toBe(
      "https://myoxus.example.test/api/templates/revisions/rev-1/cover?workspace_id=ws-1",
    );
    expect(bundle.updatedAt).toBe(Date.parse("2026-11-12T10:00:00Z"));
    expect(bundle.templates).toEqual([
      {
        id: "fc-basic",
        diagramType: "flowchart",
        category: "processes",
        complexity: "starter",
        title: "Basic Flow",
        description: "A simple workflow.",
        tags: ["flow", "starter"],
        sourceUrl:
          "https://myoxus.example.test/api/templates/revisions/rev-1/diagrams/fc-basic/source?workspace_id=ws-1",
        previewUrl:
          "https://myoxus.example.test/api/templates/revisions/rev-1/diagrams/fc-basic/preview?workspace_id=ws-1",
        bundleTemplateId: "bundle-mermaid-1",
        bundleSlug: "starter-mermaid",
        bundleRevisionId: "rev-1",
        bundleVersion: "1.0.0",
        bundleTitle: "Starter Mermaid",
        format: "mermaid",
      },
      {
        id: "fc-advanced",
        diagramType: "flowchart",
        category: "software",
        complexity: "advanced",
        title: "Complex Pipeline",
        description: "Multi-stage deployment flow.",
        tags: ["ci"],
        sourceUrl:
          "https://myoxus.example.test/api/templates/revisions/rev-1/diagrams/fc-advanced/source?workspace_id=ws-1",
        previewUrl: null,
        bundleTemplateId: "bundle-mermaid-1",
        bundleSlug: "starter-mermaid",
        bundleRevisionId: "rev-1",
        bundleVersion: "1.0.0",
        bundleTitle: "Starter Mermaid",
        format: "mermaid",
      },
    ]);
  });

  test("loadDiagramTemplateSource reuses cache per revisionId, deduplicates in-flight calls, and invalidates on new revisionId", async () => {
    let resolveFirst!: (response: Response) => void;
    const firstResponsePromise = new Promise<Response>((resolve) => {
      resolveFirst = resolve;
    });
    const fetchImpl = vi
      .fn()
      .mockReturnValueOnce(firstResponsePromise)
      .mockResolvedValueOnce(
        new Response("flowchart TD\n  A --> C\n", { status: 200 }),
      );
    const { service } = createServiceFixture({ fetchImpl });

    const entryV1 = {
      bundleRevisionId: "rev-1",
      id: "fc-basic",
      sourceUrl:
        "https://myoxus.example.test/api/templates/revisions/rev-1/diagrams/fc-basic/source",
    };

    // Concurrent calls for the same revision deduplicate into a single fetch.
    const inFlightA = service.loadDiagramTemplateSource(entryV1);
    const inFlightB = service.loadDiagramTemplateSource(entryV1);
    expect(fetchImpl).toHaveBeenCalledTimes(1);
    expect(fetchImpl).toHaveBeenCalledWith(entryV1.sourceUrl, {
      credentials: "include",
      signal: undefined,
      throwOnHttpError: false,
    });

    resolveFirst(new Response("flowchart TD\n  A --> B\n", { status: 200 }));
    await expect(inFlightA).resolves.toBe("flowchart TD\n  A --> B\n");
    await expect(inFlightB).resolves.toBe("flowchart TD\n  A --> B\n");

    // Subsequent call for the same workspace + revision + template hits cache.
    await expect(service.loadDiagramTemplateSource(entryV1)).resolves.toBe(
      "flowchart TD\n  A --> B\n",
    );
    expect(fetchImpl).toHaveBeenCalledTimes(1);

    // Updating bundleRevisionId immediately bypasses the stale cache entry.
    const entryV2 = {
      bundleRevisionId: "rev-2",
      id: "fc-basic",
      sourceUrl:
        "https://myoxus.example.test/api/templates/revisions/rev-2/diagrams/fc-basic/source",
    };
    await expect(service.loadDiagramTemplateSource(entryV2)).resolves.toBe(
      "flowchart TD\n  A --> C\n",
    );
    expect(fetchImpl).toHaveBeenCalledTimes(2);
  });

  test("loadDiagramTemplateSource throws cleanly on HTTP error without caching failure", async () => {
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(new Response("Not found", { status: 404 }))
      .mockResolvedValueOnce(
        new Response("sequenceDiagram\n  A->>B: Hi\n", { status: 200 }),
      );
    const { service } = createServiceFixture({ fetchImpl });
    const entry = {
      bundleRevisionId: "rev-err",
      id: "seq-1",
      sourceUrl:
        "https://myoxus.example.test/api/templates/revisions/rev-err/diagrams/seq-1/source",
    };

    await expect(service.loadDiagramTemplateSource(entry)).rejects.toThrow(
      "Failed to load diagram template source (404)",
    );
    await expect(service.loadDiagramTemplateSource(entry)).resolves.toBe(
      "sequenceDiagram\n  A->>B: Hi\n",
    );
    expect(fetchImpl).toHaveBeenCalledTimes(2);
  });
});
