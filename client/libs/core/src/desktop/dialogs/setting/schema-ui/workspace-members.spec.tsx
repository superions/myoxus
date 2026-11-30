// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { Permission, WorkspaceMemberStatus } from "@myoxus/graphql";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

const capabilities: Record<string, boolean> = {
  Workspace_Users_Manage: true,
  Workspace_Administrators_Manage: true,
  Workspace_TransferOwner: false,
};

const adjustMemberPermission = vi.fn(async () => undefined);
const inviteMembers = vi.fn(async (emails: string[]) =>
  emails.map((email) => ({
    email,
    sentSuccess: !email.includes("fail"),
  })),
);
const revalidateMembers = vi.fn();
const revalidateQuota = vi.fn();
const notifySuccess = vi.fn();

const mockMembers = [
  {
    id: "member-1",
    name: "Member One",
    email: "member1@myoxus.test",
    avatarUrl: null,
    permission: Permission.Collaborator,
    directRole: Permission.Collaborator,
    ouRole: Permission.Manager,
    ouNames: ["Engineering"],
    status: WorkspaceMemberStatus.Accepted,
  },
];

vi.mock("@myoxus/core/components/guard", () => ({
  useGuard: (action: string) => Boolean(capabilities[action]),
}));

vi.mock("@myoxus/core/components/hooks/myoxus-async-hooks", () => ({
  useAsyncCallback: (cb: unknown) => cb,
}));

vi.mock("@myoxus/core/components/pure/file-upload", () => ({
  Upload: ({ children }: { children: React.ReactNode }) => (
    <div>{children}</div>
  ),
}));

vi.mock("../workspace-setting/members/existing-user-invite-dialog", () => ({
  ExistingUserInviteDialog: () => <div data-testid="existing-user-invite" />,
}));

vi.mock("./workspace-preferences", () => ({
  EnableCloudPanel: () => null,
}));

vi.mock("@myoxus/core/modules/permissions", () => ({
  WorkspaceMembersService: class WorkspaceMembersService {},
}));

vi.mock("@myoxus/core/modules/quota", () => ({
  WorkspaceQuotaService: class WorkspaceQuotaService {},
}));

vi.mock("@myoxus/core/modules/server", () => ({
  AuthService: class AuthService {},
}));

vi.mock("@myoxus/core/modules/share-setting", () => ({
  WorkspaceShareSettingService: class WorkspaceShareSettingService {},
}));

vi.mock("@myoxus/core/modules/workspace", () => ({
  WorkspaceService: class WorkspaceService {},
}));

vi.mock("@myoxus/infra", () => ({
  useLiveData: (value: unknown) => value,
  useService: (Service: { name: string }) => {
    switch (Service.name) {
      case "WorkspaceService":
        return {
          workspace: { id: "ws-1", flavour: "cloud", name$: "Team WS" },
        };
      case "AuthService":
        return { session: { account$: { id: "ou-manager-external" } } };
      case "WorkspaceQuotaService":
        return { quota: { revalidate: revalidateQuota } };
      case "WorkspaceShareSettingService":
        return {
          sharePreview: { inviteLink$: null, waitForRevalidation: vi.fn() },
        };
      default:
        return {
          members: {
            PAGE_SIZE: 8,
            pageMembers$: mockMembers,
            memberCount$: mockMembers.length,
            pageNum$: 0,
            isLoading$: false,
            error$: null,
            revalidate: revalidateMembers,
            setPageNum: vi.fn(),
          },
          adjustMemberPermission,
          approveMember: vi.fn(),
          revokeMember: vi.fn(),
          inviteMembers,
          generateInviteLink: vi.fn(),
          revokeInviteLink: vi.fn(),
        };
    }
  },
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {
        t: (key: string) => key,
      },
      {
        get(target, prop: string) {
          if (prop in target) return (target as Record<string, unknown>)[prop];
          return (params?: Record<string, string>) =>
            params ? `${prop}:${JSON.stringify(params)}` : prop;
        },
      },
    ),
}));

vi.mock("@myoxus/ui-facade", async (original) => {
  const actual = await original<typeof import("@myoxus/ui-facade")>();
  return {
    ...actual,
    notify: Object.assign(vi.fn(), {
      success: (...args: unknown[]) => notifySuccess(...args),
      error: vi.fn(),
    }),
  };
});

import { CloudWorkspaceMembersPanel } from "./workspace-members";

afterEach(() => {
  cleanup();
  adjustMemberPermission.mockClear();
  inviteMembers.mockClear();
  revalidateMembers.mockClear();
  revalidateQuota.mockClear();
  notifySuccess.mockClear();
  capabilities.Workspace_Users_Manage = true;
  capabilities.Workspace_Administrators_Manage = true;
  capabilities.Workspace_TransferOwner = false;
});

describe("CloudWorkspaceMembersPanel RBAC, OU provenance & invite reporting", () => {
  test("grants External OU manager access to Manager & Admin actions while hiding owner transfer", async () => {
    render(
      <MyoxusUIProvider>
        <CloudWorkspaceMembersPanel />
      </MyoxusUIProvider>,
    );

    const row = screen.getByTestId("member-item");
    expect(row.textContent).toContain("Member One");
    expect(row.textContent).toContain("Engineering");

    const buttons = row.querySelectorAll("button");
    const menuTrigger = buttons[buttons.length - 1] as HTMLButtonElement;
    expect(menuTrigger.disabled).toBe(false);

    fireEvent.click(menuTrigger);

    const managerItem = await screen.findByRole("menuitem", {
      name: "Manager",
    });
    const adminItem = await screen.findByRole("menuitem", { name: "Admin" });
    expect(managerItem).toBeDefined();
    expect(adminItem).toBeDefined();
    expect(screen.queryByRole("menuitem", { name: /assign/i })).toBeNull();

    fireEvent.click(managerItem);
    await waitFor(() =>
      expect(adjustMemberPermission).toHaveBeenCalledWith(
        "member-1",
        Permission.Manager,
      ),
    );
  });

  test("reports actual failed invitation count instead of hardcoded zero", async () => {
    render(
      <MyoxusUIProvider>
        <CloudWorkspaceMembersPanel />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Invite Members" }));
    fireEvent.click(
      await screen.findByRole("tab", {
        name: "com.myoxus.member.invite.email-invite",
      }),
    );

    const input = await screen.findByPlaceholderText(
      "com.myoxus.member.invite.email-placeholder",
    );
    fireEvent.change(input, {
      target: { value: "ok@myoxus.test, fail@myoxus.test" },
    });
    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.member.invite.send-invites",
      }),
    );

    await waitFor(() =>
      expect(inviteMembers).toHaveBeenCalledWith([
        "ok@myoxus.test",
        "fail@myoxus.test",
      ]),
    );
    expect(notifySuccess).toHaveBeenCalledWith(
      expect.objectContaining({
        title:
          'com.myoxus.member.invite.notify.title:{"successCount":"1","failedCount":"1"}',
      }),
    );
    expect(revalidateQuota).toHaveBeenCalled();
  });
});
