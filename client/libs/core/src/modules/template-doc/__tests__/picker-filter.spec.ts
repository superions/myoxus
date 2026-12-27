/**
 * @vitest-environment happy-dom
 */
import { TemplateSuggestionReason } from "@myoxus/graphql";
import { describe, expect, test } from "vitest";

import {
  nativeSourceMetadata,
  type ResolvedTemplateSourceMetadata,
} from "../services/source-metadata";

import type { DocRecord } from "../../../modules/doc";
import {
  applyCategoryFilter,
  mapTemplateSuggestionResult,
  TemplateSuggestionSurface,
} from "../services/template-doc";
import {
  isSuggestionMenuLoading,
  resolveSuggestionDisplayTitle,
  resolveSuggestionStateLabel,
  selectRemainingTemplateDocs,
} from "../view/template-list-menu";

const fakeDoc = (id: string): DocRecord => ({ id }) as unknown as DocRecord;

const userDoc = fakeDoc("user-doc-1");
const userDoc2 = fakeDoc("user-doc-2");
const businessDailyDoc = fakeDoc("doc-business-daily");
const meetingDoc = fakeDoc("doc-meeting-agenda");
const welcomeDoc = fakeDoc("doc-welcome-myoxus");
const gettingStartedDoc = fakeDoc("doc-getting-started-myoxus");
const usingFoldersDoc = fakeDoc("doc-using-folders-myoxus");

const instanceMap: Record<string, ResolvedTemplateSourceMetadata> = {};
for (const [slug, docId] of Object.entries({
  "business-daily": businessDailyDoc.id,
  "meeting-agenda": meetingDoc.id,
  "welcome-myoxus": welcomeDoc.id,
  "getting-started-myoxus": gettingStartedDoc.id,
  "using-folders-myoxus": usingFoldersDoc.id,
})) {
  const metadata = nativeSourceMetadata(slug);
  if (!metadata) throw new Error("Missing test source metadata");
  instanceMap[docId] = metadata;
}
const meetingGuideDoc = fakeDoc("doc-meeting-templates-myoxus");
const databaseGuideDoc = fakeDoc("doc-databases-guide-myoxus");
for (const [slug, doc] of [
  ["meeting-templates-myoxus", meetingGuideDoc],
  ["databases-guide-myoxus", databaseGuideDoc],
] as const) {
  const metadata = nativeSourceMetadata(slug);
  if (!metadata) throw new Error("Missing test guide metadata");
  instanceMap[doc.id] = metadata;
}

const allDocs: DocRecord[] = [
  meetingGuideDoc,
  databaseGuideDoc,
  userDoc,
  userDoc2,
  businessDailyDoc,
  meetingDoc,
  welcomeDoc,
  gettingStartedDoc,
  usingFoldersDoc,
];

describe("applyCategoryFilter", () => {
  test("include: ['journal-daily'] keeps only the business-daily journal builtin", () => {
    const filtered = applyCategoryFilter(allDocs, instanceMap, {
      include: ["journal-daily"],
    });
    expect(filtered.map((d) => d.id)).toEqual(["doc-business-daily"]);
  });

  test("include: ['onboarding'] keeps onboarding builtins and nothing else", () => {
    const filtered = applyCategoryFilter(allDocs, instanceMap, {
      include: ["onboarding"],
    });
    expect(filtered.map((d) => d.id).sort()).toEqual([
      "doc-databases-guide-myoxus",
      "doc-getting-started-myoxus",
      "doc-meeting-templates-myoxus",
      "doc-using-folders-myoxus",
      "doc-welcome-myoxus",
    ]);
  });

  test("include drops user-created docs that have no slug → no category", () => {
    const filtered = applyCategoryFilter(allDocs, instanceMap, {
      include: ["meeting"],
    });
    expect(filtered.map((d) => d.id)).toEqual(["doc-meeting-agenda"]);
    expect(filtered.map((d) => d.id)).not.toContain(userDoc.id);
  });

  test("exclude: ['onboarding'] removes onboarding builtins but keeps user docs", () => {
    const filtered = applyCategoryFilter(allDocs, instanceMap, {
      exclude: ["onboarding"],
    });
    expect(filtered.map((d) => d.id).sort()).toEqual([
      "doc-business-daily",
      "doc-meeting-agenda",
      "user-doc-1",
      "user-doc-2",
    ]);
  });

  test("exclude: [] is a no-op", () => {
    const filtered = applyCategoryFilter(allDocs, instanceMap, {
      exclude: [],
    });
    expect(filtered).toHaveLength(allDocs.length);
  });

  test("exclude treats unknown-category docs (user-created) as pass-through", () => {
    const filtered = applyCategoryFilter([userDoc, welcomeDoc], instanceMap, {
      exclude: ["onboarding"],
    });
    expect(filtered.map((d) => d.id)).toEqual([userDoc.id]);
  });

  test("empty instanceMap means every doc is treated as user-created", () => {
    const includeFiltered = applyCategoryFilter(
      allDocs,
      {},
      {
        include: ["journal-daily"],
      },
    );
    expect(includeFiltered).toHaveLength(0);

    const excludeFiltered = applyCategoryFilter(
      allDocs,
      {},
      {
        exclude: ["onboarding"],
      },
    );
    expect(excludeFiltered).toHaveLength(allDocs.length);
  });
});

describe("mapTemplateSuggestionResult", () => {
  test("maps server-ranked template suggestions without mutating availability", () => {
    const result = mapTemplateSuggestionResult(
      TemplateSuggestionSurface.SidebarNewPage,
      {
        emptyDocumentAllowed: true,
        reconcileRequired: true,
        stale: false,
        hasNextPage: false,
        endCursor: null,
        items: [
          {
            templateId: "builtin-daily",
            templateDocId: "doc-daily",
            slug: "business-daily",
            title: "Business daily",
            description: "Daily journal",
            source: "builtin",
            titlePolicy: null,
            sourceRevisionId: null,
            updatedAt: "2026-09-12T10:00:00Z",
            category: "journal-daily",
            tags: ["document-type:daily"],
            score: 123,
            reasons: [
              TemplateSuggestionReason.WorkspacePolicy,
              TemplateSuggestionReason.InstanceOk,
            ],
            instanceState: "ok",
            available: true,
            protectedSource: false,
          },
          {
            templateId: "builtin-missing",
            templateDocId: null,
            slug: "missing",
            title: "Missing",
            description: null,
            source: "bundle",
            titlePolicy: "template",
            sourceRevisionId: "bundle-revision",
            updatedAt: "2026-09-11T10:00:00Z",
            category: null,
            tags: [],
            score: 1,
            reasons: [TemplateSuggestionReason.ReconcileRequired],
            instanceState: null,
            available: false,
            protectedSource: false,
          },
        ],
      },
    );

    expect(result.status).toBe("ready");
    expect(result.surface).toBe(TemplateSuggestionSurface.SidebarNewPage);
    expect(result.reconcileRequired).toBe(true);
    expect(result.items).toEqual([
      expect.objectContaining({
        templateId: "builtin-daily",
        templateDocId: "doc-daily",
        origin: "builtin",
        available: true,
        reasons: ["WorkspacePolicy", "InstanceOk"],
      }),
      expect.objectContaining({
        templateId: "builtin-missing",
        templateDocId: null,
        origin: "imported",
        available: false,
        reasons: ["ReconcileRequired"],
      }),
    ]);
  });

  test("treats an absent workspace result as an empty server-owned suggestion set", () => {
    const result = mapTemplateSuggestionResult(
      TemplateSuggestionSurface.AllPagesNewPage,
      null,
    );

    expect(result).toMatchObject({
      status: "ready",
      surface: TemplateSuggestionSurface.AllPagesNewPage,
      items: [],
      emptyDocumentAllowed: true,
      reconcileRequired: false,
      stale: false,
      error: null,
    });
  });
});

describe("resolveSuggestionStateLabel", () => {
  const fakeI18n = {
    "com.myoxus.templates.library.readiness.client-incompatible": () =>
      "Incompatible",
    "com.myoxus.templates.library.readiness.access-denied": () =>
      "Access denied",
    "com.myoxus.templates.library.readiness.retryable-failure": () =>
      "Retryable",
    "com.myoxus.templates.library.readiness.source-missing": () => "Missing",
    "com.myoxus.templates.library.readiness.preparing": () => "Preparing",
    "com.myoxus.template-list.reconcile-required": () => "Needs reconcile",
    "com.myoxus.template-list.unavailable": () => "Unavailable",
  } as Parameters<typeof resolveSuggestionStateLabel>[1];

  test("omits end-user suffix labels for detached usable suggestions while preserving readiness states", () => {
    expect(
      resolveSuggestionStateLabel(
        { available: true, reasons: ["WorkspacePolicy", "Detached"] },
        fakeI18n,
      ),
    ).toBeNull();
    expect(
      resolveSuggestionStateLabel(
        { available: false, reasons: ["Detached"] },
        fakeI18n,
      ),
    ).toBe("Unavailable");
    expect(
      resolveSuggestionStateLabel(
        { available: false, reasons: ["IncompatibleClient"] },
        fakeI18n,
      ),
    ).toBe("Incompatible");
    expect(
      resolveSuggestionStateLabel(
        { available: false, reasons: ["AccessDenied"] },
        fakeI18n,
      ),
    ).toBe("Access denied");
    expect(
      resolveSuggestionStateLabel(
        { available: false, reasons: ["RetryableFailure"] },
        fakeI18n,
      ),
    ).toBe("Retryable");
    expect(
      resolveSuggestionStateLabel(
        { available: false, reasons: ["SourceMissing"] },
        fakeI18n,
      ),
    ).toBe("Missing");
    expect(
      resolveSuggestionStateLabel(
        { available: false, reasons: ["Preparing"] },
        fakeI18n,
      ),
    ).toBe("Preparing");
    expect(
      resolveSuggestionStateLabel(
        { available: false, reasons: ["ReconcileRequired"] },
        fakeI18n,
      ),
    ).toBe("Needs reconcile");
    expect(
      resolveSuggestionStateLabel({ available: false, reasons: [] }, fakeI18n),
    ).toBe("Unavailable");
  });
});

describe("selectRemainingTemplateDocs", () => {
  test("suppresses local templateDocs whenever a suggestionSurface is set and preserves them otherwise", () => {
    const localDocs = [userDoc, meetingDoc];
    expect(
      selectRemainingTemplateDocs(
        TemplateSuggestionSurface.AllPagesNewPage,
        localDocs,
      ),
    ).toEqual([]);
    expect(
      selectRemainingTemplateDocs(
        TemplateSuggestionSurface.SidebarNewPage,
        localDocs,
      ),
    ).toEqual([]);
    expect(
      selectRemainingTemplateDocs(
        TemplateSuggestionSurface.BuildingBlock,
        localDocs,
      ),
    ).toEqual([]);
    expect(
      selectRemainingTemplateDocs(
        TemplateSuggestionSurface.DatabaseRowTemplate,
        localDocs,
      ),
    ).toEqual([]);
    expect(selectRemainingTemplateDocs(undefined, localDocs)).toBe(localDocs);
  });
});

describe("isSuggestionMenuLoading", () => {
  test("treats idle, loading, and surface-mismatch states as loading for surface-backed menus", () => {
    expect(
      isSuggestionMenuLoading(
        TemplateSuggestionSurface.AllPagesNewPage,
        { surface: null, status: "idle" },
        false,
      ),
    ).toBe(true);
    expect(
      isSuggestionMenuLoading(
        TemplateSuggestionSurface.AllPagesNewPage,
        {
          surface: TemplateSuggestionSurface.BuildingBlock,
          status: "ready",
        },
        false,
      ),
    ).toBe(true);
    expect(
      isSuggestionMenuLoading(
        TemplateSuggestionSurface.AllPagesNewPage,
        {
          surface: TemplateSuggestionSurface.AllPagesNewPage,
          status: "loading",
        },
        false,
      ),
    ).toBe(true);
    expect(
      isSuggestionMenuLoading(
        TemplateSuggestionSurface.AllPagesNewPage,
        {
          surface: TemplateSuggestionSurface.AllPagesNewPage,
          status: "ready",
        },
        false,
      ),
    ).toBe(false);
    expect(
      isSuggestionMenuLoading(
        TemplateSuggestionSurface.AllPagesNewPage,
        {
          surface: TemplateSuggestionSurface.AllPagesNewPage,
          status: "error",
        },
        false,
      ),
    ).toBe(false);
    expect(
      isSuggestionMenuLoading(
        undefined,
        { surface: null, status: "idle" },
        false,
      ),
    ).toBe(false);
    expect(
      isSuggestionMenuLoading(
        undefined,
        { surface: null, status: "idle" },
        true,
      ),
    ).toBe(true);
  });
});

describe("resolveSuggestionDisplayTitle", () => {
  const fakeI18n = {
    "com.myoxus.templates.library.source.restricted": () => "Restricted",
    Untitled: () => "Untitled",
  } as Parameters<typeof resolveSuggestionDisplayTitle>[1];

  test("strips placeholders, falls back to Untitled for empty custom titles, and masks AccessDenied", () => {
    expect(
      resolveSuggestionDisplayTitle(
        { title: "Arbeitstag · {{date}}", reasons: [] },
        fakeI18n,
      ),
    ).toBe("Arbeitstag");
    expect(
      resolveSuggestionDisplayTitle({ title: "", reasons: [] }, fakeI18n),
    ).toBe("Untitled");
    expect(
      resolveSuggestionDisplayTitle({ title: "   ", reasons: [] }, fakeI18n),
    ).toBe("Untitled");
    expect(
      resolveSuggestionDisplayTitle(
        { title: "Secret", reasons: ["AccessDenied"] },
        fakeI18n,
      ),
    ).toBe("Restricted");
  });
});
