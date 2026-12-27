// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";
import {
  applyUpdate,
  Doc as YDoc,
  encodeStateAsUpdate,
  Array as YArray,
  Map as YMap,
  Text as YText,
} from "yjs";

import type {
  PresentationLayoutsPayload,
  TemplateSuggestionMenuItem,
  WorkspaceDiagramTemplateEntryDescriptor,
  WorkspacePresentationTemplateDescriptor,
} from "../services/template-doc";
import {
  extractPresentationTemplateApplyPayload,
  materializeInitialPresentationDeck,
} from "../services/presentation-template-materializer";
import {
  mergeTemplateCatalogRows,
  assistantLibrarySourcePath,
  parseAssistantLibraryRoute,
  parseTemplateCatalogRouteState,
  selectDiagramTemplates,
  selectPresentationTemplates,
  selectTemplateCatalogRows,
  templateCatalogRouteSearch,
} from "./catalog-model";

const suggestion = (
  templateId: string,
  origin: TemplateSuggestionMenuItem["origin"],
  category: string | null = null,
): TemplateSuggestionMenuItem => ({
  templateId,
  templateDocId: `doc-${templateId}`,
  title: templateId,
  description: `${templateId} description`,
  origin,
  updatedAt: 100,
  category,
  tags: category ? [category] : [],
  score: 0,
  reasons: [],
  instanceState: "ok",
  available: true,
  protectedSource: true,
});

describe("template catalog model", () => {
  test("keeps authoritative origins and leaves unproven native sources unknown", () => {
    const rows = mergeTemplateCatalogRows(
      [
        suggestion("builtin", "builtin", "meeting"),
        suggestion("imported", "imported", "building-blocks"),
        suggestion("welcome", "builtin", "onboarding"),
      ],
      [
        {
          docId: "doc-builtin",
          title: "Builtin",
          updatedAt: 200,
          templateId: "builtin",
          origin: undefined,
        },
        {
          docId: "custom",
          title: "Custom",
          updatedAt: 300,
          templateId: null,
          origin: "custom",
        },
        {
          docId: "unresolved",
          title: "Unresolved",
          updatedAt: null,
          templateId: undefined,
          origin: undefined,
        },
        {
          docId: "wrong-surface-registry-source",
          title: "Assigned source omitted by the authoritative surface",
          updatedAt: null,
          templateId: "registry-source",
          origin: undefined,
          registryBacked: true,
        },
      ],
    );

    expect(
      rows.map(({ templateId, origin, managed, category, tags }) => ({
        templateId,
        origin,
        managed,
        category,
        tags,
      })),
    ).toEqual([
      {
        templateId: "builtin",
        origin: "builtin",
        managed: true,
        category: "meeting",
        tags: ["meeting"],
      },
      {
        templateId: "imported",
        origin: "imported",
        managed: true,
        category: "building-blocks",
        tags: ["building-blocks"],
      },
      {
        templateId: "custom",
        origin: "custom",
        managed: false,
        category: null,
        tags: [],
      },
      {
        templateId: "unresolved",
        origin: "unknown",
        managed: false,
        category: null,
        tags: [],
      },
    ]);
  });

  test("strips raw template placeholders from catalog suggestion and native display titles", () => {
    const rows = mergeTemplateCatalogRows(
      [
        {
          ...suggestion("handover", "imported", "work"),
          title: "Übergabe · {{input.gegenstand}}",
        },
        {
          ...suggestion("daily", "builtin", "journal-daily"),
          title: "Arbeitstag · {{date}}",
        },
      ],
      [
        {
          docId: "custom-standup",
          title: "Stand-up · {{input.team}} · {{date}}",
          updatedAt: 300,
          templateId: null,
          origin: "custom",
        },
      ],
    );

    expect(rows.map((row) => row.title)).toEqual([
      "Übergabe",
      "Arbeitstag",
      "Stand-up",
    ]);
  });

  test("round-trips list context and filters the complete supplied inventory", () => {
    const state = parseTemplateCatalogRouteState(
      new URLSearchParams("q=alp&origin=custom&sort=updated-desc"),
    );
    expect(templateCatalogRouteSearch(state).toString()).toBe(
      "q=alp&origin=custom&sort=updated-desc",
    );

    const rows = mergeTemplateCatalogRows(
      [suggestion("alpha-block", "custom", "building-blocks")],
      [
        {
          docId: "alpha",
          title: "Alpha",
          updatedAt: 20,
          templateId: null,
          origin: "custom",
        },
        {
          docId: "beta",
          title: "Beta",
          updatedAt: 10,
          templateId: null,
          origin: "custom",
        },
      ],
    );
    expect(
      selectTemplateCatalogRows(rows, state).map((row) => row.docId),
    ).toEqual(["alpha"]);

    const blocks = parseTemplateCatalogRouteState(
      new URLSearchParams(
        "q=alp&origin=custom&sort=updated-desc&type=building-blocks&tag=building-blocks",
      ),
    );
    expect(
      selectTemplateCatalogRows(rows, blocks).map((row) => row.templateId),
    ).toEqual(["alpha-block"]);
    expect(templateCatalogRouteSearch(blocks).toString()).toBe(
      "q=alp&origin=custom&sort=updated-desc&type=building-blocks&tag=building-blocks",
    );
  });

  test("preserves Registry readiness reasons and explicit source protection", () => {
    const missing = {
      ...suggestion("missing", "imported"),
      templateDocId: null,
      available: false,
      reasons: ["ReconcileRequired", "SourceMissing"],
      protectedSource: false,
    };
    const restricted = {
      ...suggestion("restricted", "builtin"),
      templateDocId: null,
      title: "",
      available: false,
      reasons: ["AccessDenied", "Redacted"],
      protectedSource: true,
    };

    const rows = mergeTemplateCatalogRows([missing, restricted], []);

    expect(
      rows.map(({ readiness, readinessReasons, managed }) => ({
        readiness,
        readinessReasons,
        managed,
      })),
    ).toEqual([
      {
        readiness: "source-missing",
        readinessReasons: ["ReconcileRequired", "SourceMissing"],
        managed: false,
      },
      {
        readiness: "access-denied",
        readinessReasons: ["AccessDenied", "Redacted"],
        managed: true,
      },
    ]);
  });
});

test("qualified Library links round-trip and malformed associations never become ordinary inventory", () => {
  const input = {
    identity: {
      id: "example.project",
      version: "1.0.0",
      digest: "a".repeat(64),
    },
    step: "setup",
    group: "guides",
    sourceDigest: "b".repeat(64),
  };
  const url = new URL(
    assistantLibrarySourcePath(input),
    "https://workspace.example",
  );
  expect(parseAssistantLibraryRoute(url.searchParams)).toEqual({
    kind: "source",
    input,
  });
  const filtered = templateCatalogRouteSearch(
    {
      ...parseTemplateCatalogRouteState(url.searchParams),
      type: "building-blocks",
      tag: "technical-projects",
    },
    url.searchParams,
  );
  expect(parseAssistantLibraryRoute(filtered)).toEqual({
    kind: "source",
    input,
  });
  expect(parseAssistantLibraryRoute(new URLSearchParams("q=project"))).toEqual({
    kind: "none",
  });
  for (const key of url.searchParams.keys()) {
    const partial = new URLSearchParams(url.searchParams);
    partial.delete(key);
    expect(parseAssistantLibraryRoute(partial)).toEqual({ kind: "invalid" });
  }
  url.searchParams.append("assistantId", input.identity.id);
  expect(parseAssistantLibraryRoute(url.searchParams)).toEqual({
    kind: "invalid",
  });
});

describe("presentation templates library & Edgeless materialization", () => {
  test("round-trips type=presentations route state and filters/sorts presentation templates", () => {
    const state = parseTemplateCatalogRouteState(
      new URLSearchParams("type=presentations&q=clean&sort=name-desc"),
    );
    expect(state).toEqual({
      type: "presentations",
      tag: null,
      search: "clean",
      origin: "all",
      sort: "name-desc",
    });
    expect(templateCatalogRouteSearch(state).toString()).toBe(
      "q=clean&sort=name-desc&type=presentations",
    );

    const templates: WorkspacePresentationTemplateDescriptor[] = [
      {
        templateId: "tpl-exec",
        slug: "myoxus-executive-16x9",
        revisionId: "rev-exec",
        version: "1.0.0",
        title: "Myoxus Executive 16:9",
        description: "Executive dark slide deck",
        category: "presentations",
        tags: ["presentation"],
        aspectRatio: "16:9",
        slideSize: { width: 1280, height: 720 },
        theme: {
          primaryFont: "Inter",
          headingFont: "Inter",
          background: "#0f172a",
          foreground: "#f8fafc",
          accent: "#38bdf8",
          palette: ["#38bdf8"],
        },
        coverUrl: "/api/templates/revisions/rev-exec/preview",
        layoutsUrl: "/api/templates/revisions/rev-exec/layouts",
        layouts: [],
        updatedAt: 200,
      },
      {
        templateId: "tpl-clean",
        slug: "myoxus-clean-16x9",
        revisionId: "rev-clean",
        version: "1.0.0",
        title: "Myoxus Clean 16:9",
        description: "Clean modern deck",
        category: "presentations",
        tags: ["presentation"],
        aspectRatio: "16:9",
        slideSize: { width: 1280, height: 720 },
        theme: {
          primaryFont: "Inter",
          headingFont: "Inter",
          background: "#ffffff",
          foreground: "#0f172a",
          accent: "#2563eb",
          palette: ["#2563eb"],
        },
        coverUrl: "/api/templates/revisions/rev-clean/preview",
        layoutsUrl: "/api/templates/revisions/rev-clean/layouts",
        layouts: [],
        updatedAt: 100,
      },
    ];

    expect(
      selectPresentationTemplates(templates, state).map((item) => item.slug),
    ).toEqual(["myoxus-clean-16x9"]);
    expect(
      selectPresentationTemplates(templates, {
        search: "",
        sort: "updated-desc",
      }).map((item) => item.slug),
    ).toEqual(["myoxus-executive-16x9", "myoxus-clean-16x9"]);
  });

  test("materializes initial Title + Content Edgeless slides with bound presentationDeckMeta and live slide numbers", () => {
    const sourceDoc = new YDoc();
    const blocks = sourceDoc.getMap<YMap<unknown>>("blocks");
    sourceDoc.transact(() => {
      const page = new YMap<unknown>();
      page.set("sys:id", "page-1");
      page.set("sys:flavour", "myoxus:page");
      page.set("prop:title", new YText("Layouts"));
      const pageChildren = new YArray<string>();
      pageChildren.push(["surf-1"]);
      page.set("sys:children", pageChildren);
      blocks.set("page-1", page);

      const surface = new YMap<unknown>();
      surface.set("sys:id", "surf-1");
      surface.set("sys:flavour", "myoxus:surface");
      const surfChildren = new YArray<string>();
      const boxed = new YMap<unknown>();
      const elements = new YMap<YMap<unknown>>();
      boxed.set("value", elements);
      surface.set("prop:elements", boxed);
      surface.set("sys:children", surfChildren);
      blocks.set("surf-1", surface);

      const addLayout = (
        frameId: string,
        layoutId: string,
        presIdx: string,
        x: number,
      ) => {
        const frame = new YMap<unknown>();
        frame.set("sys:id", frameId);
        frame.set("sys:flavour", "myoxus:frame");
        frame.set("prop:title", new YText(layoutId));
        frame.set("prop:slideLayout", layoutId);
        frame.set("prop:presentationIndex", presIdx);
        frame.set("prop:xywh", JSON.stringify([x, 0, 1280, 720]));
        const childMap = new YMap<boolean>();
        const numId = `num-${layoutId}`;
        childMap.set(numId, true);
        frame.set("prop:childElementIds", childMap);
        blocks.set(frameId, frame);
        surfChildren.push([frameId]);

        const numEl = new YMap<unknown>();
        numEl.set("id", numId);
        numEl.set("type", "text");
        numEl.set("deckRole", "slide-number");
        numEl.set("xywh", JSON.stringify([x + 1200, 680, 60, 24]));
        numEl.set("text", new YText("0 / 0"));
        elements.set(numId, numEl);
      };

      addLayout("frm-title", "title", "a0", 0);
      addLayout("frm-section", "section", "a1", 1500);
      addLayout("frm-content", "content", "a2", 3000);
    });

    const payload: PresentationLayoutsPayload = {
      templateId: "tpl-clean",
      slug: "myoxus-clean-16x9",
      revisionId: "rev-clean",
      version: "1.0.0",
      title: "Myoxus Clean 16:9",
      presentation: {
        aspectRatio: "16:9",
        slideSize: { width: 1280, height: 720 },
        theme: {
          primaryFont: "Inter",
          headingFont: "Inter",
          background: "#ffffff",
          foreground: "#0f172a",
          accent: "#2563eb",
          palette: ["#2563eb"],
        },
        layouts: [
          {
            id: "title",
            role: "title",
            title: "Title",
            previewPath: "previews/title.webp",
          },
          {
            id: "section",
            role: "section",
            title: "Section",
            previewPath: "previews/section.webp",
          },
          {
            id: "content",
            role: "content",
            title: "Content",
            previewPath: "previews/content.webp",
          },
        ],
        defaultTransition: { type: "fade", durationMs: 400 },
      },
      yjsUpdateBase64: Buffer.from(encodeStateAsUpdate(sourceDoc)).toString(
        "base64",
      ),
      assets: [],
    };
    sourceDoc.destroy();

    const result = materializeInitialPresentationDeck(payload, {
      slug: "myoxus-clean-16x9",
      version: "1.0.0",
      title: "Myoxus Clean 16:9",
    });

    expect(result.slideCount).toBe(2);
    const outDoc = new YDoc();
    applyUpdate(outDoc, result.update);
    const outBlocks = outDoc.getMap<YMap<unknown>>("blocks");
    const outSurface = outBlocks.get("surf-1")!;
    expect(outSurface.get("prop:presentationDeckMeta")).toMatchObject({
      templateId: "myoxus-clean-16x9",
      templateVersion: "1.0.0",
      aspectRatio: "16:9",
      theme: {
        primaryColor: "#2563eb",
        accentColor: "#2563eb",
        backgroundColor: "#ffffff",
        textColor: "#0f172a",
        headingFont: "Inter",
        bodyFont: "Inter",
      },
      defaultTransition: { type: "fade", durationMs: 400 },
    });

    // Only Title + Content frames survive, with sequential indices & shifted coordinates.
    expect(outBlocks.has("frm-title")).toBe(true);
    expect(outBlocks.has("frm-content")).toBe(true);
    expect(outBlocks.has("frm-section")).toBe(false);
    expect(outBlocks.get("frm-title")?.get("prop:presentationIndex")).toBe(
      "a0",
    );
    expect(outBlocks.get("frm-content")?.get("prop:presentationIndex")).toBe(
      "a1",
    );
    expect(outBlocks.get("frm-content")?.get("prop:xywh")).toBe(
      JSON.stringify([1440, 0, 1280, 720]),
    );

    const outElements = (outSurface.get("prop:elements") as YMap<unknown>).get(
      "value",
    ) as YMap<YMap<unknown>>;
    expect(outElements.has("num-section")).toBe(false);
    expect(
      (
        outElements.get("num-title")?.get("text") as YText | undefined
      )?.toString(),
    ).toBe("1 / 2");
    expect(
      (
        outElements.get("num-content")?.get("text") as YText | undefined
      )?.toString(),
    ).toBe("2 / 2");
    outDoc.destroy();
  });

  test("extractPresentationTemplateApplyPayload preserves z-order index over alphabetical childElementIds", () => {
    const sourceDoc = new YDoc();
    const blocks = sourceDoc.getMap<YMap<unknown>>("blocks");
    sourceDoc.transact(() => {
      const surface = new YMap<unknown>();
      surface.set("sys:id", "surf-1");
      surface.set("sys:flavour", "myoxus:surface");
      const boxed = new YMap<unknown>();
      const elements = new YMap<YMap<unknown>>();
      boxed.set("value", elements);
      surface.set("prop:elements", boxed);
      blocks.set("surf-1", surface);

      const frame = new YMap<unknown>();
      frame.set("sys:id", "frm-1");
      frame.set("sys:flavour", "myoxus:frame");
      frame.set("prop:title", new YText("Two Column"));
      frame.set("prop:slideLayout", "two-column");
      frame.set("prop:presentationIndex", "a0");
      frame.set("prop:xywh", JSON.stringify([0, 0, 960, 540]));
      const childMap = new YMap<boolean>();
      // Insert alphabetically (etxt before shp) to mirror JSON serialization order.
      childMap.set("etxt-body", true);
      childMap.set("shp-card", true);
      frame.set("prop:childElementIds", childMap);
      blocks.set("frm-1", frame);

      const etxt = new YMap<unknown>();
      etxt.set("sys:id", "etxt-body");
      etxt.set("sys:flavour", "myoxus:edgeless-text");
      etxt.set("prop:xywh", JSON.stringify([60, 120, 400, 200]));
      etxt.set("prop:index", "a2");
      blocks.set("etxt-body", etxt);

      const shp = new YMap<unknown>();
      shp.set("id", "shp-card");
      shp.set("type", "shape");
      shp.set("deckRole", "master-chrome");
      shp.set("xywh", JSON.stringify([48, 108, 424, 224]));
      shp.set("index", "a0");
      elements.set("shp-card", shp);
    });

    const payload: PresentationLayoutsPayload = {
      templateId: "tpl-exec",
      slug: "myoxus-executive-16x9",
      revisionId: "rev-exec",
      version: "1.0.0",
      title: "Executive",
      presentation: {
        aspectRatio: "16:9",
        slideSize: { width: 960, height: 540 },
        theme: {
          primaryFont: "Inter",
          background: "#f8fafc",
          foreground: "#0f172a",
          accent: "#2563eb",
        },
        layouts: [
          {
            id: "two-column",
            role: "two-column",
            title: "Two Column",
            previewPath: "previews/two-column.webp",
          },
        ],
      },
      yjsUpdateBase64: Buffer.from(encodeStateAsUpdate(sourceDoc)).toString(
        "base64",
      ),
      assets: [],
    };
    sourceDoc.destroy();

    const extracted = extractPresentationTemplateApplyPayload(payload, {
      slug: "myoxus-executive-16x9",
      version: "1.0.0",
      title: "Executive",
    });
    expect(
      extracted.applyPayload.layouts[0]?.elements.map((el) => el.id),
    ).toEqual(["shp-card", "etxt-body"]);
  });
});

describe("diagram templates library route state & selection", () => {
  test("round-trips type=diagrams route state and filters/sorts diagram templates by search, format, and category", () => {
    const state = parseTemplateCatalogRouteState(
      new URLSearchParams("type=diagrams&q=approval&sort=name-desc"),
    );
    expect(state).toEqual({
      type: "diagrams",
      tag: null,
      search: "approval",
      origin: "all",
      sort: "name-desc",
    });
    expect(templateCatalogRouteSearch(state).toString()).toBe(
      "q=approval&sort=name-desc&type=diagrams",
    );

    const makeDiagramEntry = (
      overrides: Partial<WorkspaceDiagramTemplateEntryDescriptor> & {
        id: string;
        title: string;
      },
      updatedAt: number,
    ) => ({
      diagramType: "flowchart",
      category: "processes",
      complexity: "starter" as const,
      description: "Diagram starter",
      tags: [] as readonly string[],
      sourceUrl: `/api/templates/revisions/rev-1/diagrams/${overrides.id}/source`,
      previewUrl: `/api/templates/revisions/rev-1/diagrams/${overrides.id}/preview`,
      bundleTemplateId: "bundle-mermaid",
      bundleSlug: "myoxus-mermaid-templates",
      bundleRevisionId: "rev-1",
      bundleVersion: "1.0.0",
      bundleTitle: "Mermaid Starter Pack",
      format: "mermaid" as const,
      ...overrides,
      updatedAt,
    });

    const entries = [
      makeDiagramEntry(
        {
          id: "bpmn-approval",
          title: "Invoice Approval Process",
          description: "BPMN 2.0 multi-step approval workflow",
          diagramType: "bpmn",
          category: "processes",
          complexity: "advanced",
          tags: ["finance", "governance"],
          bundleTemplateId: "bundle-bpmn",
          bundleSlug: "myoxus-bpmn-templates",
          bundleTitle: "BPMN Starter Pack",
          format: "bpmn",
        },
        300,
      ),
      makeDiagramEntry(
        {
          id: "fc-approval",
          title: "Release Approval Flowchart",
          description: "Simple change gate",
          diagramType: "flowchart",
          category: "processes",
          complexity: "starter",
          tags: ["release"],
        },
        100,
      ),
      makeDiagramEntry(
        {
          id: "er-billing",
          title: "Billing Ledger Schema",
          description: "Relational invoice entities",
          diagramType: "erDiagram",
          category: "data",
          complexity: "advanced",
          tags: ["sql", "finance"],
        },
        200,
      ),
    ];

    expect(
      selectDiagramTemplates(entries, state).map((item) => item.id),
    ).toEqual(["fc-approval", "bpmn-approval"]);

    expect(
      selectDiagramTemplates(entries, {
        search: "finance",
        sort: "name-asc",
        format: "bpmn",
        category: "processes",
      }).map((item) => item.id),
    ).toEqual(["bpmn-approval"]);

    expect(
      selectDiagramTemplates(entries, {
        search: "",
        sort: "updated-desc",
        format: "mermaid",
        category: "data",
      }).map((item) => item.id),
    ).toEqual(["er-billing"]);

    expect(
      selectDiagramTemplates(entries, {
        search: "",
        sort: "updated-desc",
      }).map((item) => item.id),
    ).toEqual(["bpmn-approval", "er-billing", "fc-approval"]);
  });
});
