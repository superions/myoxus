// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import type { Member } from "@myoxus/core/modules/permissions";
import { PublicUserService } from "@myoxus/core/modules/server";
import { I18n } from "@myoxus/i18n";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const infraMocks = vi.hoisted(() => ({
  useLiveData: vi.fn(),
  useService: vi.fn(),
}));

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  return {
    ...actual,
    useLiveData: infraMocks.useLiveData,
    useService: infraMocks.useService,
  };
});

vi.mock("../mobile", () => ({
  ConfigModal: ({ children, open }: { children: ReactNode; open: boolean }) =>
    open ? <div data-testid="config-modal">{children}</div> : null,
}));

import {
  MemberSelector,
  MemberSelectorInline,
  WorkspaceMemberPicker,
} from "./index";

const members = [
  {
    avatarUrl: "",
    email: "alice@myoxus.local",
    id: "alice-id",
    name: "Alice",
  },
  {
    avatarUrl: "",
    email: "bob@myoxus.local",
    id: "bob-id",
    name: "Bob",
  },
] as Member[];

const memberSearchService = {
  loadMore: vi.fn(),
  reset: vi.fn(),
  result$: Symbol("member-search-results"),
  search: vi.fn(),
};

const publicUserService = {
  isLoading$: vi.fn(() => Symbol("public-user-loading")),
  publicUser$: vi.fn(() => Symbol("public-user")),
  revalidate: vi.fn(),
};

function renderWithProvider(ui: ReactNode) {
  return render(<MyoxusUIProvider>{ui}</MyoxusUIProvider>);
}

describe("MemberSelector facade migration", () => {
  beforeEach(() => {
    vi.stubGlobal("BUILD_CONFIG", { isMobileEdition: false });
    infraMocks.useService.mockImplementation((service: unknown) =>
      service === PublicUserService ? publicUserService : memberSearchService,
    );
    infraMocks.useLiveData.mockImplementation((source) =>
      source === memberSearchService.result$ ? members : null,
    );
    memberSearchService.loadMore.mockClear();
    memberSearchService.reset.mockClear();
    memberSearchService.search.mockClear();
    if (!Element.prototype.scrollIntoView) {
      Element.prototype.scrollIntoView = vi.fn();
    }
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    infraMocks.useLiveData.mockReset();
    infraMocks.useService.mockReset();
  });

  test("renders selector chrome through facade menu badge and avatar primitives", () => {
    const onChange = vi.fn();

    renderWithProvider(<MemberSelector selected={[]} onChange={onChange} />);

    const panel = screen.getByTestId("tags-editor-popup");
    expect(panel.dataset.myoxusUiRole).toBe("member-selector-panel");
    expect(memberSearchService.reset).toHaveBeenCalledTimes(1);
    expect(memberSearchService.loadMore).toHaveBeenCalledTimes(1);
    expect(
      panel.querySelector("[data-myoxus-ui-role='member-selector-input-slot']"),
    ).toBeTruthy();

    const alice = screen.getByRole("menuitem", { name: /alice/i });
    expect(alice.dataset.myoxusUiRole).toBe("menu-item");
    expect(
      alice.querySelector("[data-myoxus-ui-role='avatar:user']"),
    ).toBeTruthy();

    fireEvent.click(alice);
    expect(onChange).toHaveBeenCalledWith(["alice-id"]);
  });

  test("keeps keyboard search selection functional without CSS class queries", () => {
    const onChange = vi.fn();

    renderWithProvider(<MemberSelector selected={[]} onChange={onChange} />);

    const input = screen.getByPlaceholderText(
      I18n[
        "com.myoxus.settings.workspace.organization.members.user-search-placeholder"
      ](),
    );
    fireEvent.keyDown(input, { key: "ArrowDown" });

    const alice = screen.getByRole("menuitem", { name: /alice/i });
    expect(alice.dataset.active).toBe("true");

    fireEvent.keyDown(input, { key: "Enter" });
    expect(onChange).toHaveBeenCalledWith(["alice-id"]);
  });

  test("WorkspaceMemberPicker selects and removes members through Mantine PillCombobox", () => {
    const onChange = vi.fn();
    const { rerender } = renderWithProvider(
      <WorkspaceMemberPicker selectedMembers={[]} onChange={onChange} />,
    );

    const input = screen.getByRole("textbox");
    fireEvent.focus(input);
    expect(memberSearchService.reset).toHaveBeenCalled();

    const option = screen.getByRole("option", { name: /alice/i });
    fireEvent.click(option);
    expect(onChange).toHaveBeenCalledWith([members[0]]);

    rerender(
      <MyoxusUIProvider env="test">
        <WorkspaceMemberPicker
          selectedMembers={[members[0]!]}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Backspace" });
    expect(onChange).toHaveBeenLastCalledWith([]);
  });

  test("WorkspaceMemberPicker uses localized empty state and localized pill remove label", () => {
    infraMocks.useLiveData.mockImplementation((source) =>
      source === memberSearchService.result$ ? [] : null,
    );
    const { container } = renderWithProvider(
      <WorkspaceMemberPicker
        selectedMembers={[members[0]!]}
        onChange={vi.fn()}
      />,
    );

    const expectedLabel = I18n["com.myoxus.common.remove-item"]({
      item: "Alice",
    });
    const removeBtn = container.querySelector(
      `button[aria-label="${expectedLabel}"]`,
    );
    expect(removeBtn).toBeTruthy();

    fireEvent.focus(screen.getByRole("textbox"));
    expect(
      screen.getByText(
        I18n[
          "com.myoxus.settings.workspace.organization.members.user-search-empty"
        ](),
      ),
    ).toBeTruthy();
    expect(screen.queryByText(/no tags/i)).toBeNull();
  });

  test("single-select MemberSelector fires onSelectionComplete on deselect and MemberSelectorInline wraps placeholder in list item", () => {
    const onChange = vi.fn();
    const onSelectionComplete = vi.fn();
    renderWithProvider(
      <MemberSelector
        selectionMode="single"
        selected={["alice-id"]}
        onChange={onChange}
        onSelectionComplete={onSelectionComplete}
      />,
    );

    fireEvent.click(screen.getByRole("menuitem", { name: /alice/i }));
    expect(onChange).toHaveBeenCalledWith([]);
    expect(onSelectionComplete).toHaveBeenCalledTimes(1);

    cleanup();
    const { container } = renderWithProvider(
      <MemberSelectorInline
        selected={[]}
        onChange={vi.fn()}
        placeholder="Pick member"
      />,
    );
    const listItem = container.querySelector(
      "li[data-myoxus-ui-role='badge-list-item']",
    );
    expect(listItem?.textContent).toContain("Pick member");
  });
});
