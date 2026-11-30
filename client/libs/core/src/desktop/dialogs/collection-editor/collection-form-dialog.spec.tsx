// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import {
  type CollectionInfo,
  CollectionService,
} from "@myoxus/core/modules/collection";
import {
  CollectionRulesService,
  type FilterParams,
} from "@myoxus/core/modules/collection-rules";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { TagService } from "@myoxus/core/modules/tag";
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
import { afterEach, describe, expect, test, vi } from "vitest";

const state = vi.hoisted(() => ({
  services: new Map<unknown, unknown>(),
  watchCalls: [] as Array<Record<string, unknown>>,
  updateCollection: vi.fn(),
}));

vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useService: (token: unknown) => state.services.get(token),
  useServiceOptional: (token: unknown) => state.services.get(token),
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      { language: "en" },
      {
        get: (target, prop) =>
          prop in target
            ? (target as Record<PropertyKey, unknown>)[prop]
            : () => String(prop),
      },
    ),
  Trans: ({ i18nKey }: { i18nKey: string }) => <span>{i18nKey}</span>,
  i18nTime: () => "1h ago",
}));

vi.mock("@myoxus/core/components/explorer/pages-view", () => ({
  createDocExplorerContext: (opts: Record<string, unknown>) => opts,
  DocExplorerContext: {
    Provider: ({ children }: { children: React.ReactNode }) => children,
  },
  DocListItemComponent: ({ itemId }: { itemId: string }) => (
    <div data-testid={`preview-doc-${itemId}`}>{itemId}</div>
  ),
}));

vi.mock("@myoxus/core/components/filter", () => ({
  AddFilterMenu: () => null,
  Filters: ({
    filters,
    onChange,
  }: {
    filters: FilterParams[];
    onChange: (next: FilterParams[]) => void;
  }) => (
    <div data-testid="rules-filters-count">
      <span>{filters.length}</span>
      <button
        type="button"
        data-testid="clear-rules-btn"
        onClick={() => onChange([])}
      >
        clear
      </button>
    </div>
  ),
}));

import { CollectionEditorDialog } from "./collection-form-dialog";

const SAMPLE_FILTER: FilterParams = {
  type: "property",
  key: "system:tags",
  method: "include",
  value: "tag-1",
};

function setupCollectionServices(initialInfo?: Partial<CollectionInfo>) {
  const info$ = new LiveData<CollectionInfo>(
    (initialInfo ?? {}) as CollectionInfo,
  );
  const entry$ = new LiveData<{ info$: LiveData<CollectionInfo> } | undefined>({
    info$,
  });

  state.services.clear();
  state.watchCalls = [];
  state.updateCollection.mockReset();

  state.services.set(CollectionService, {
    collection$: () => entry$,
    updateCollection: state.updateCollection,
  });
  state.services.set(CollectionRulesService, {
    watch: (params: Record<string, unknown>) => {
      state.watchCalls.push(params);
      return {
        subscribe: ({
          next,
        }: {
          next: (res: { groups: Array<{ items: string[] }> }) => void;
        }) => {
          next({ groups: [{ items: ["doc-1", "doc-2"] }] });
          return { unsubscribe: vi.fn() };
        },
      };
    },
  });
  state.services.set(DocDisplayMetaService, {
    title$: (id: string) => new LiveData(`Doc ${id}`),
    icon$: () => new LiveData(() => <span />),
  });
  state.services.set(DocsService, {
    list: {
      doc$: () =>
        new LiveData({
          trash$: new LiveData(false),
          primaryMode$: new LiveData("page"),
          meta$: new LiveData({ updatedDate: 1_700_000_000_000 }),
        }),
    },
  });
  state.services.set(TagService, {
    tagList: { tagsByPageId$: () => new LiveData([]) },
  });

  return { info$, entry$ };
}

afterEach(cleanup);

describe("CollectionEditorDialog", () => {
  test("resyncs form state when async collection data hydrates and excludes trash/empty journals from rules preview", async () => {
    const { info$ } = setupCollectionServices({
      id: "col-1",
      name: "",
      allowList: [],
      rules: { filters: [] },
    });

    render(
      <MyoxusUIProvider>
        <CollectionEditorDialog collectionId="col-1" close={vi.fn()} />
      </MyoxusUIProvider>,
    );

    // Async Yjs hydration arrives with existing allowList & filters
    await act(async () => {
      info$.value = {
        id: "col-1",
        name: "QA Dialogs",
        allowList: ["doc-1"],
        rules: { filters: [SAMPLE_FILTER] },
      };
    });

    // Switches to rule tab because persisted filters are non-empty and mode was omitted
    const saveButton = await screen.findByTestId("save-collection");
    expect(screen.getByTestId("preview-doc-doc-1").isConnected).toBe(true);

    // Verify rules preview excludes trash and empty journals
    const ruleWatch = state.watchCalls.find(
      (call) =>
        Array.isArray(call.filters) &&
        (call.filters as FilterParams[]).some((f) => f.key === "system:tags"),
    ) as { extraFilters: FilterParams[] } | undefined;
    expect(ruleWatch?.extraFilters).toContainEqual({
      type: "system",
      key: "trash",
      method: "is",
      value: "false",
    });
    expect(ruleWatch?.extraFilters).toContainEqual({
      type: "system",
      key: "empty-journal",
      method: "is",
      value: "false",
    });

    // Save persists hydrated values, not empty initial state
    fireEvent.click(saveButton);
    expect(state.updateCollection).toHaveBeenCalledWith(
      "col-1",
      expect.objectContaining({
        allowList: ["doc-1"],
        rules: { filters: [SAMPLE_FILTER] },
      }),
    );
  });

  test("preserves uncommitted page selections across tab switches and restores them via Reset", async () => {
    setupCollectionServices({
      id: "col-2",
      name: "Manual Collection",
      allowList: ["doc-1"],
      rules: { filters: [] },
    });

    render(
      <MyoxusUIProvider>
        <CollectionEditorDialog collectionId="col-2" close={vi.fn()} />
      </MyoxusUIProvider>,
    );

    // Toggle doc-2 on the Pages tab without clicking Save
    const doc2Checkbox = (await screen.findByRole("checkbox", {
      name: "Doc doc-2",
    })) as HTMLInputElement;
    fireEvent.click(doc2Checkbox);
    expect(doc2Checkbox.checked).toBe(true);

    // Switch to Rules tab and verify doc-2 was preserved in allowList
    fireEvent.click(
      screen.getByRole("tab", { name: "com.myoxus.editCollection.rules" }),
    );
    await waitFor(() =>
      expect(screen.getByTestId("preview-doc-doc-2").isConnected).toBe(true),
    );

    // Click Reset and verify allowList reverts back to persisted ["doc-1"]
    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.editCollection.rules.reset",
      }),
    );
    await waitFor(() =>
      expect(screen.queryByTestId("preview-doc-doc-2")).toBeNull(),
    );
    expect(screen.getByTestId("preview-doc-doc-1").isConnected).toBe(true);
  });
});
