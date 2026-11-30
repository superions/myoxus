// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import {
  CollectionRulesService,
  type FilterParams,
} from "@myoxus/core/modules/collection-rules";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { TagService } from "@myoxus/core/modules/tag";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const state = vi.hoisted(() => ({
  services: new Map<unknown, unknown>(),
  watchCalls: [] as Array<Record<string, unknown>>,
  addFilterPayload: {
    type: "property",
    key: "system:tags",
    method: "include",
    value: "tag-1",
  } as FilterParams,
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
  i18nTime: (_ts: number, opts?: { relative?: boolean }) =>
    opts?.relative ? "2h ago" : "2026-11-30 10:00",
}));

vi.mock("@myoxus/core/components/filter", () => ({
  AddFilterMenu: ({ onAdd }: { onAdd: (filter: FilterParams) => void }) => (
    <button
      type="button"
      data-testid="mock-add-filter"
      onClick={() => onAdd(state.addFilterPayload)}
    >
      Add filter
    </button>
  ),
  Filters: ({ filters }: { filters: FilterParams[] }) => (
    <div data-testid="mock-active-filters">{filters.length}</div>
  ),
}));

import { EntitySelectorModal } from "./entity-selector-modal";
import { WorkspaceDocPicker } from "./workspace-doc-picker";

beforeEach(() => {
  state.services.clear();
  state.watchCalls = [];
});

afterEach(cleanup);

describe("EntitySelectorModal", () => {
  test("clicking the checkbox toggles selection once without row-click double toggle", () => {
    const onBeforeConfirm = vi.fn((ids: string[], proceed: () => void) => {
      proceed();
      return ids;
    });
    render(
      <MyoxusUIProvider>
        <EntitySelectorModal
          title="Select tags"
          items={[
            { id: "t1", name: "Alpha" },
            { id: "t2", name: "Beta" },
          ]}
          initialIds={[]}
          searchPlaceholder="Search"
          emptyTitle="Empty"
          getLabel={(item) => item.name}
          testIdPrefix="tag-selector-item"
          renderIcon={() => <span />}
          onBeforeConfirm={onBeforeConfirm}
          onClose={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    const alphaCheckbox = screen.getByRole("checkbox", {
      name: "Alpha",
    }) as HTMLInputElement;
    expect(alphaCheckbox.checked).toBe(false);

    fireEvent.click(alphaCheckbox);
    expect(alphaCheckbox.checked).toBe(true);

    const betaRow = screen.getByTestId("tag-selector-item-t2");
    fireEvent.click(betaRow);
    expect(
      (screen.getByRole("checkbox", { name: "Beta" }) as HTMLInputElement)
        .checked,
    ).toBe(true);

    fireEvent.click(screen.getByTestId("doc-selector-confirm-button"));
    expect(onBeforeConfirm).toHaveBeenCalledWith(
      ["t1", "t2"],
      expect.any(Function),
    );
  });
});

describe("WorkspaceDocPicker", () => {
  function setupPickerServices() {
    state.services.set(CollectionRulesService, {
      watch: (params: Record<string, unknown>) => {
        state.watchCalls.push(params);
        return {
          subscribe: ({
            next,
          }: {
            next: (res: { groups: Array<{ items: string[] }> }) => void;
          }) => {
            next({ groups: [{ items: ["doc-1"] }] });
            return { unsubscribe: vi.fn() };
          },
        };
      },
    });
    state.services.set(DocDisplayMetaService, {
      title$: (id: string) => new LiveData(`Title ${id}`),
      icon$: () => new LiveData(() => <span data-testid="doc-icon" />),
    });
    state.services.set(DocsService, {
      list: {
        doc$: () =>
          new LiveData({
            meta$: new LiveData({
              createDate: 1_700_000_000_000,
              updatedDate: 1_700_000_100_000,
            }),
          }),
      },
    });
    state.services.set(TagService, {
      tagList: {
        tagsByPageId$: () =>
          new LiveData([
            {
              id: "tag-a",
              value$: new LiveData("Release"),
              color$: new LiveData("tag.blue"),
            },
          ]),
      },
    });
  }

  test("excludes trash and empty journals even when active filter rules are added, avoids nested checkbox in button, and renders date & tags", async () => {
    setupPickerServices();
    const onConfirm = vi.fn();

    render(
      <MyoxusUIProvider>
        <WorkspaceDocPicker initialIds={[]} onConfirm={onConfirm} />
      </MyoxusUIProvider>,
    );

    const row = screen.getByTestId("select-page-row-doc-1");
    const checkbox = screen.getByRole("checkbox", {
      name: "Title doc-1",
    }) as HTMLInputElement;
    expect(checkbox.closest("button")).toBeNull();
    expect(row.tagName).toBe("LABEL");
    expect(screen.getByText("Release").isConnected).toBe(true);
    expect(screen.getByText("2h ago").isConnected).toBe(true);

    // Toggle via checkbox click
    fireEvent.click(checkbox);
    expect(checkbox.checked).toBe(true);

    // Open filter menu and add a rule
    fireEvent.click(screen.getByLabelText("com.myoxus.filter"));
    fireEvent.click(await screen.findByTestId("mock-add-filter"));

    const lastCall = state.watchCalls.at(-1) as {
      filters: FilterParams[];
      extraFilters: FilterParams[];
      orderBy: { type: string; key: string; desc: boolean };
    };
    expect(lastCall.filters).toContainEqual(state.addFilterPayload);
    expect(lastCall.extraFilters).toContainEqual({
      type: "system",
      key: "trash",
      method: "is",
      value: "false",
    });
    expect(lastCall.extraFilters).toContainEqual({
      type: "system",
      key: "empty-journal",
      method: "is",
      value: "false",
    });
    expect(lastCall.orderBy).toEqual({
      type: "system",
      key: "updatedAt",
      desc: true,
    });

    fireEvent.click(screen.getByTestId("doc-selector-confirm-button"));
    expect(onConfirm).toHaveBeenCalledWith(["doc-1"]);
  });
});
