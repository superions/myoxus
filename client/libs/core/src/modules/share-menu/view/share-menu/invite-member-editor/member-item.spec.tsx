// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { WorkspaceMemberPicker } from "@myoxus/core/components/member-selector";
import {
  type Member,
  MemberSearchService,
} from "@myoxus/core/modules/permissions";
import { WorkspaceMemberStatus } from "@myoxus/graphql";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

const acceptedMember = {
  avatarUrl: "",
  email: "alice@myoxus.local",
  id: "alice-id",
  name: "Alice",
  status: WorkspaceMemberStatus.Accepted,
} as Member;

const pendingMember = {
  avatarUrl: "",
  email: "pending@myoxus.local",
  id: "pending-id",
  name: "Pending Person",
  status: WorkspaceMemberStatus.UnderReview,
} as Member;

const searchResult$ = new LiveData<Member[]>([acceptedMember, pendingMember]);
const searchLoading$ = new LiveData<boolean>(false);
const searchError$ = new LiveData<unknown>(null);

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  return {
    ...actual,
    useService: (token: unknown) => {
      if (token === MemberSearchService) {
        return {
          error$: searchError$,
          isLoading$: searchLoading$,
          loadMore: vi.fn(),
          reset: vi.fn(),
          result$: searchResult$,
          search: vi.fn(),
        };
      }
      return {};
    },
  };
});

function renderWithProvider(ui: ReactNode) {
  return render(<MyoxusUIProvider>{ui}</MyoxusUIProvider>);
}

describe("share menu invite member picker flow", () => {
  afterEach(() => {
    cleanup();
  });

  test("filters unaccepted members and selects an accepted member from combobox results", () => {
    const onChange = vi.fn();

    renderWithProvider(
      <WorkspaceMemberPicker
        emptyText="No members found"
        filterMember={(m) => m.status === WorkspaceMemberStatus.Accepted}
        onChange={onChange}
        placeholder="Search workspace members"
        selectedMembers={[]}
      />,
    );

    const input = screen.getByPlaceholderText("Search workspace members");
    fireEvent.focus(input);

    expect(screen.getByText("Alice")).toBeTruthy();
    expect(screen.getByText("alice@myoxus.local")).toBeTruthy();
    expect(screen.queryByText("Pending Person")).toBeNull();

    fireEvent.click(screen.getByText("Alice"));
    expect(onChange).toHaveBeenCalledWith([acceptedMember]);
  });

  test("renders selected invite members as removable pills", () => {
    const onChange = vi.fn();

    renderWithProvider(
      <WorkspaceMemberPicker
        onChange={onChange}
        placeholder="Search workspace members"
        selectedMembers={[acceptedMember]}
      />,
    );

    expect(screen.getAllByText("Alice").length).toBeGreaterThanOrEqual(1);
    const removeButtons = screen.getAllByRole("button", { hidden: true });
    fireEvent.click(removeButtons[0]!);
    expect(onChange).toHaveBeenCalledWith([]);
  });
});
