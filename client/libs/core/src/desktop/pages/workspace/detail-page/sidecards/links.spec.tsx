// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import {
  findWordBoundaryMentionRange,
  linkFirstUnlinkedMentionInStore,
} from "@myoxus/core/components/document-links/document-unlinked-mentions";
import { DocService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { DocLinksService } from "@myoxus/core/modules/doc-link";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { DocumentGraphTargetState } from "@myoxus/graphql";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import type { AnchorHTMLAttributes } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";
import * as Y from "yjs";

import { DocumentLinksSidecard } from "./links";

const fixture = vi.hoisted(() => ({
  openDoc: vi.fn(),
  gql: vi.fn(),
  docLinksService: null as unknown,
  displayMeta: null as unknown,
}));

vi.mock("@myoxus/core/components/guard", () => ({
  useGuard: () => true,
}));

vi.mock("@myoxus/core/components/myoxus/reference-link", () => ({
  MyoxusPageReference: ({ pageId }: { pageId: string }) => (
    <a href={`/${pageId}`} data-testid={`ref-${pageId}`}>
      {pageId}
    </a>
  ),
  MyoxusSharedPageReference: ({ pageId }: { pageId: string }) => (
    <a href={`/${pageId}`}>{pageId}</a>
  ),
}));

vi.mock("@myoxus/core/modules/workbench", () => ({
  WorkbenchService: class WorkbenchService {},
  WorkbenchLink: ({
    to,
    ...props
  }: AnchorHTMLAttributes<HTMLAnchorElement> & {
    to: { pathname: string; search: string };
  }) => <a href={`${to.pathname}${to.search}`} {...props} />,
}));

vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useServices: () => ({
    workspaceService: {
      workspace: { id: "ws-1", openOptions: { isSharedMode: false } },
    },
    docLinksService: fixture.docLinksService,
  }),
  useServiceOptional: (service: unknown) => {
    if (service === DocDisplayMetaService) return fixture.displayMeta;
    if (service === WorkbenchService) {
      return { workbench: { openDoc: fixture.openDoc } };
    }
    if (service === WorkspaceService) {
      return {
        workspace: {
          id: "ws-1",
          flavour: "myoxus-cloud",
          openOptions: { isSharedMode: false },
        },
      };
    }
    if (service === WorkspaceServerService) {
      return {
        server: {
          scope: {
            get: () => ({ gql: fixture.gql }),
          },
        },
      };
    }
    if (service === DocService) {
      return { doc: { id: "current-doc" } };
    }
    if (service === DocLinksService) return fixture.docLinksService;
    return undefined;
  },
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {},
      {
        get: (_target, key) => () => String(key),
      },
    ),
}));

afterEach(() => {
  cleanup();
  fixture.openDoc.mockClear();
  fixture.gql.mockReset();
});

describe("DocumentLinksSidecard", () => {
  test("renders live backlinks, outgoing, and unlinked mentions tabs with filtering, collapse, and split-view action", async () => {
    fixture.gql.mockResolvedValue({
      workspace: {
        id: "ws-1",
        documentUnlinkedMentions: [
          {
            sourceDocId: "uuid-unlinked-1",
            sourceExternalId: "source-unlinked",
            sourceTitle: "Architecture Notes",
            matchedTerm: "Myoxus Graph",
            snippet: "See Myoxus Graph for topology details.",
            matchCount: 2,
            updatedAt: "2026-12-06T00:00:00Z",
          },
        ],
      },
    });
    fixture.docLinksService = {
      backlinks: {
        backlinks$: new LiveData([
          {
            docId: "source-a",
            blockId: "blk-1",
            markdownPreview: "Mentions PostgreSQL replication setup.",
            displayMode: "page",
          },
          {
            docId: "source-b",
            blockId: "blk-2",
            markdownPreview: "Links to frontend theme guide.",
            displayMode: "page",
          },
        ]),
        databaseReferences$: new LiveData([]),
        isLoaded$: new LiveData(true),
        acquireLoadDemand: vi.fn(() => vi.fn()),
      },
      links: {
        links$: new LiveData([
          {
            docId: "target-1",
            rawDocId: "target-1",
            title: "Design Tokens",
            targetState: DocumentGraphTargetState.Available,
          },
        ]),
        isLoaded$: new LiveData(true),
        acquireLoadDemand: vi.fn(() => vi.fn()),
      },
    };
    const titles = new Map([
      ["source-a", new LiveData("Database Runbook")],
      ["source-b", new LiveData("Theme System")],
      ["target-1", new LiveData("Design Tokens")],
    ]);
    fixture.displayMeta = {
      title$: vi.fn((id: string) => titles.get(id) ?? new LiveData(id)),
    };
    const rendered = render(
      <MyoxusUIProvider env="test">
        <DocumentLinksSidecard />
      </MyoxusUIProvider>,
    );

    const backlinksTab = rendered.getByTestId(
      "document-links-sidecard-tab-backlinks",
    );
    expect(backlinksTab.textContent).toContain("2");
    const tabLabelNode = backlinksTab.querySelector(
      '[data-myoxus-ui-role="typography:text:label-compact"]',
    ) as HTMLElement | null;
    expect(tabLabelNode).not.toBeNull();
    expect(tabLabelNode?.style.color).toBe("inherit");
    expect(
      rendered.getByTestId("document-links-sidecard-tab-outgoing").textContent,
    ).toContain("1");

    expect(rendered.getByTestId("ref-source-a")).toBeDefined();
    expect(rendered.getByTestId("ref-source-b")).toBeDefined();

    // Filter backlinks by preview text / doc title.
    const filter = rendered.getByTestId("document-links-filter-input");
    fireEvent.change(filter, { target: { value: "PostgreSQL" } });
    expect(rendered.queryByTestId("ref-source-a")).not.toBeNull();
    expect(rendered.queryByTestId("ref-source-b")).toBeNull();

    // Clear filter and collapse all groups.
    fireEvent.change(filter, { target: { value: "" } });
    fireEvent.click(rendered.getByTestId("document-links-collapse-toggle"));
    expect(rendered.queryByText(/PostgreSQL/)).toBeNull();

    // Split view button opens the linking doc beside the current view.
    fireEvent.click(rendered.getByTestId("document-links-open-split-source-a"));
    expect(fixture.openDoc).toHaveBeenCalledWith("source-a", { at: "beside" });

    // Switch to Outgoing tab.
    fireEvent.click(
      rendered.getByTestId("document-links-sidecard-tab-outgoing"),
    );
    expect(rendered.getByTestId("ref-target-1")).toBeDefined();

    // Switch to Unlinked tab and verify mention row + count.
    await waitFor(() => {
      expect(
        rendered.getByTestId("document-links-sidecard-tab-unlinked")
          .textContent,
      ).toContain("1");
    });
    fireEvent.click(
      rendered.getByTestId("document-links-sidecard-tab-unlinked"),
    );
    expect(
      rendered.getByTestId("document-unlinked-mention-source-unlinked"),
    ).toBeDefined();
    expect(
      rendered.getByTestId("document-unlinked-link-source-unlinked"),
    ).toBeDefined();
  });

  test("findWordBoundaryMentionRange and linkFirstUnlinkedMentionInStore replace plain-text mentions safely", () => {
    expect(
      findWordBoundaryMentionRange(
        "See MyoxusGraph and Myoxus Graph!",
        "Myoxus Graph",
      ),
    ).toEqual({ start: 20, length: 12 });
    expect(findWordBoundaryMentionRange("NoGraphHere", "Graph")).toBeNull();

    const yDoc = new Y.Doc();
    const yText = yDoc.getText("p1");
    yText.insert(0, "Code Myoxus Graph then Myoxus Graph here.");
    yText.format(5, 12, { code: true });

    const fakeStore = {
      readonly: false,
      hasFixedText: () => false,
      captureSync: vi.fn(),
      transact: (fn: () => void) => fn(),
      blocks: {
        peek: () => ({
          p1: {
            model: {
              id: "p1",
              flavour: "myoxus:paragraph",
              text: { yText },
            },
          },
        }),
      },
    } as unknown as Parameters<typeof linkFirstUnlinkedMentionInStore>[0];

    expect(
      linkFirstUnlinkedMentionInStore(fakeStore, "Myoxus Graph", "target-doc"),
    ).toBe(true);

    const delta = yText.toDelta();
    expect(delta).toEqual([
      { insert: "Code " },
      { insert: "Myoxus Graph", attributes: { code: true } },
      { insert: " then " },
      {
        insert: " ",
        attributes: {
          reference: { type: "LinkedPage", pageId: "target-doc" },
        },
      },
      { insert: " here." },
    ]);
  });
});
