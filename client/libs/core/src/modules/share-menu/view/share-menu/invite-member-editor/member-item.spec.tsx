// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { EditorService } from "@myoxus/core/modules/editor";
import {
  DocGrantedUsersService,
  type GrantedUser,
  type Member,
  MemberSearchService,
  WorkspacePermissionService,
} from "@myoxus/core/modules/permissions";
import { ServerService } from "@myoxus/core/modules/server";
import { ShareInfoService } from "@myoxus/core/modules/share-doc";
import {
  AccessAndInviteTab,
  PrivateLinkCopyFooter,
  ShareCollaboratorInvite,
} from "@myoxus/core/modules/share-menu/access-and-invite";
import { SharePageButton } from "@myoxus/core/modules/share-menu/share-panel";
import { WorkspaceShareSettingService } from "@myoxus/core/modules/share-setting";
import {
  type Workspace,
  type WorkspaceMetadata,
  WorkspaceService,
} from "@myoxus/core/modules/workspace";
import { DocRole, PublicDocMode, WorkspaceMemberStatus } from "@myoxus/graphql";
import { LiveData } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import type { Store } from "@virgultum/editor/store";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const guardState = vi.hoisted(() => ({
  permissions: {
    Doc_Publish: true,
    Doc_TransferOwner: true,
    Doc_Users_Manage: true,
    Workspace_Administrators_Manage: true,
    Workspace_Settings_Update: true,
  } as Record<string, boolean>,
}));

const enableServerMock = vi.hoisted(() => vi.fn());
const onClickCopyLinkMock = vi.hoisted(() => vi.fn());
const trackOpenMock = vi.hoisted(() => vi.fn());

vi.mock("@myoxus/core/components/guard", () => ({
  useGuard: (permission: string) => guardState.permissions[permission] ?? false,
}));

vi.mock("@myoxus/core/components/hooks/myoxus/use-enable-server", () => ({
  useEnableServer: () => enableServerMock,
}));

vi.mock("@myoxus/core/components/hooks/myoxus/use-share-url", () => ({
  useSharingUrl: () => ({ onClickCopyLink: onClickCopyLinkMock }),
}));

vi.mock("@myoxus/core/modules/workspace", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@myoxus/core/modules/workspace")>();
  return {
    ...actual,
    canUseLocalWorkspaces: () => true,
  };
});

vi.mock("@myoxus/track", () => ({
  default: {
    $: {
      sharePanel: {
        $: {
          copyShareLink: vi.fn(),
          createShareLink: vi.fn(),
          inviteUserDocRole: vi.fn(),
          modifyDocDefaultRole: vi.fn(),
          modifyUserDocRole: vi.fn(),
          open: trackOpenMock,
          openPublicShareControl: vi.fn(),
          revokeShareLink: vi.fn(),
        },
      },
    },
  },
}));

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

const grantedCollaborator = {
  role: DocRole.Editor,
  user: {
    avatarUrl: "",
    email: "bob@myoxus.local",
    id: "bob-id",
    name: "Bob",
  },
} as GrantedUser;

const grantUsersRoleMock = vi.fn();
const updateUserRoleMock = vi.fn();
const revokeUsersRoleMock = vi.fn();
const loadMoreMock = vi.fn();
const resetMock = vi.fn();
const revalidateShareInfoMock = vi.fn();
const revalidatePreviewMock = vi.fn();

// Stable singleton service & LiveData instances prevent infinite re-render loops.
const live = {
  enableSharing$: new LiveData<boolean | null>(true),
  grantedUserCount$: new LiveData<number>(1),
  grantedUsers$: new LiveData<GrantedUser[]>([grantedCollaborator]),
  isOwner$: new LiveData<boolean>(false),
  isRevalidating$: new LiveData<boolean>(false),
  isShared$: new LiveData<boolean>(false),
  publicDeliveryEnabled$: new LiveData<boolean | null>(true),
  publiclyAccessible$: new LiveData<boolean | null>(true),
  shareInfo$: new LiveData<{
    defaultRole: DocRole;
    isShared: boolean;
    mode: PublicDocMode | null;
  } | null>({
    defaultRole: DocRole.Reader,
    isShared: false,
    mode: PublicDocMode.Page,
  }),
  sharedMode$: new LiveData<PublicDocMode | null>(PublicDocMode.Page),
  workspacePublic$: new LiveData<boolean | null>(true),
};

const memberSearchServiceMock = {
  error$: new LiveData<unknown>(null),
  isLoading$: new LiveData<boolean>(false),
  loadMore: vi.fn(),
  reset: vi.fn(),
  result$: new LiveData<Member[]>([acceptedMember, pendingMember]),
  search: vi.fn(),
};

const docGrantedUsersServiceMock = {
  error$: new LiveData<unknown>(null),
  grantUsersRole: grantUsersRoleMock,
  grantedUserCount$: live.grantedUserCount$,
  grantedUsers$: live.grantedUsers$,
  hasMore$: new LiveData<boolean>(false),
  isLoading$: new LiveData<boolean>(false),
  loadMore: loadMoreMock,
  reset: resetMock,
  revokeUsersRole: revokeUsersRoleMock,
  updateDocDefaultRole: vi.fn(),
  updateUserRole: updateUserRoleMock,
};

const shareInfoServiceMock = {
  shareInfo: {
    disableShare: vi.fn(),
    enableShare: vi.fn(),
    error$: new LiveData<unknown>(null),
    info$: live.shareInfo$,
    isRevalidating$: live.isRevalidating$,
    isShared$: live.isShared$,
    revalidate: revalidateShareInfoMock,
    sharedMode$: live.sharedMode$,
  },
};

const workspaceShareSettingServiceMock = {
  sharePreview: {
    enableSharing$: live.enableSharing$,
    error$: new LiveData<unknown>(null),
    isLoading$: new LiveData<boolean>(false),
    public$: live.workspacePublic$,
    publicDeliveryEnabled$: live.publicDeliveryEnabled$,
    publiclyAccessible$: live.publiclyAccessible$,
    revalidate: revalidatePreviewMock,
  },
};

const workspacePermissionServiceMock = {
  permission: {
    isOwner$: live.isOwner$,
  },
};

const serverServiceMock = {
  server: { baseUrl: "https://myoxus.example", id: "myoxus-cloud" },
};

const workspaceServiceMock = { workspace: { id: "ws-1" } };
const workspaceDialogServiceMock = { open: vi.fn() };
const editorServiceMock = {
  editor: {
    doc: { id: "doc-1", virgultumDoc: { id: "doc-1" } },
    editorContainer$: new LiveData(null),
    mode$: new LiveData<"page" | "edgeless">("page"),
    selectedPageBlocks: () => [],
  },
};

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  return {
    ...actual,
    useService: (token: unknown) => {
      if (token === MemberSearchService) return memberSearchServiceMock;
      if (token === DocGrantedUsersService) return docGrantedUsersServiceMock;
      if (token === ShareInfoService) return shareInfoServiceMock;
      if (token === WorkspaceShareSettingService) {
        return workspaceShareSettingServiceMock;
      }
      if (token === WorkspacePermissionService) {
        return workspacePermissionServiceMock;
      }
      if (token === ServerService) return serverServiceMock;
      if (token === WorkspaceService) return workspaceServiceMock;
      if (token === WorkspaceDialogService) return workspaceDialogServiceMock;
      if (token === EditorService) return editorServiceMock;
      return {};
    },
  };
});

function renderWithProvider(ui: ReactNode) {
  return render(<MyoxusUIProvider>{ui}</MyoxusUIProvider>);
}

const dummyPage = { id: "doc-1" } as unknown as Store;
const dummyWorkspaceMeta = {
  flavour: "myoxus-cloud",
  id: "ws-1",
} as WorkspaceMetadata;

describe("share-menu behavioral parity (FIX-A1)", () => {
  beforeEach(() => {
    guardState.permissions = {
      Doc_Publish: true,
      Doc_TransferOwner: true,
      Doc_Users_Manage: true,
      Workspace_Administrators_Manage: true,
      Workspace_Settings_Update: true,
    };
    live.shareInfo$.next({
      defaultRole: DocRole.Reader,
      isShared: false,
      mode: PublicDocMode.Page,
    });
    live.enableSharing$.next(true);
    live.grantedUsers$.next([grantedCollaborator]);
    live.grantedUserCount$.next(1);
    live.isOwner$.next(false);
    live.isRevalidating$.next(false);
    live.isShared$.next(false);
    live.publicDeliveryEnabled$.next(true);
    live.publiclyAccessible$.next(true);
    live.sharedMode$.next(PublicDocMode.Page);
    live.workspacePublic$.next(true);
    grantUsersRoleMock.mockReset().mockResolvedValue(undefined);
    updateUserRoleMock.mockReset().mockResolvedValue(true);
    revokeUsersRoleMock.mockReset().mockResolvedValue(undefined);
    loadMoreMock.mockReset();
    resetMock.mockReset();
    enableServerMock.mockReset();
    onClickCopyLinkMock.mockReset();
    trackOpenMock.mockReset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  test("ShareCollaboratorInvite defaults to DocRole.Manager, filters unaccepted members, and emits Invitation sent toast", async () => {
    const successSpy = vi.spyOn(notify, "success").mockImplementation(() => "");

    renderWithProvider(<ShareCollaboratorInvite excludedUserIds={[]} />);

    const input = screen.getByRole("textbox");
    fireEvent.focus(input);

    expect(screen.getByText("Alice")).toBeTruthy();
    expect(screen.queryByText("Pending Person")).toBeNull();

    fireEvent.click(screen.getByText("Alice"));
    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.share-menu.invite-editor.invite",
      }),
    );

    await waitFor(() => {
      expect(grantUsersRoleMock).toHaveBeenCalledWith(
        ["alice-id"],
        DocRole.Manager,
      );
    });
    expect(successSpy).toHaveBeenCalledWith({ title: "Invitation sent" });
  });

  test("AccessAndInviteTab renders public status semantics for private, public active, and suspended publication in Tab 1", () => {
    // 1. Private doc: shows no-access status key, never imperative revoke action
    const { unmount: unmountPrivate } = renderWithProvider(
      <AccessAndInviteTab
        currentPage={dummyPage}
        workspaceMetadata={dummyWorkspaceMeta}
      />,
    );
    expect(screen.getByTestId("share-link-menu-trigger").textContent).toContain(
      "com.myoxus.share-menu.option.link.no-access",
    );
    expect(screen.queryByText("com.myoxus.public-sharing.revoke")).toBeNull();
    unmountPrivate();

    // 2. Public active doc: shows status.page + status.public badge + integrated URL input bar
    live.isShared$.next(true);
    live.publiclyAccessible$.next(true);
    live.sharedMode$.next(PublicDocMode.Page);
    const { unmount: unmountPublic } = renderWithProvider(
      <AccessAndInviteTab
        currentPage={dummyPage}
        workspaceMetadata={dummyWorkspaceMeta}
      />,
    );
    expect(screen.getByTestId("share-link-menu-trigger").textContent).toContain(
      "com.myoxus.public-sharing.status.page",
    );
    expect(
      screen.getByText("com.myoxus.public-sharing.status.public"),
    ).toBeTruthy();
    const urlInput = screen.getByDisplayValue(
      "https://myoxus.example/public/ws-1/doc-1",
    );
    expect(urlInput.getAttribute("readonly")).not.toBeNull();
    unmountPublic();

    // 3. Suspended publication on private workspace: shows status.suspended + workspace-private boundary message
    live.isShared$.next(true);
    live.publiclyAccessible$.next(false);
    live.publicDeliveryEnabled$.next(true);
    live.enableSharing$.next(true);
    live.workspacePublic$.next(false);
    renderWithProvider(
      <AccessAndInviteTab
        currentPage={dummyPage}
        workspaceMetadata={dummyWorkspaceMeta}
      />,
    );
    expect(screen.getByTestId("share-link-menu-trigger").textContent).toContain(
      "com.myoxus.public-sharing.status.suspended",
    );
    expect(
      screen.getByText("com.myoxus.public-sharing.workspace-private"),
    ).toBeTruthy();
    expect(
      screen.queryByText("com.myoxus.public-sharing.unavailable.title"),
    ).toBeNull();
  });

  test("AccessAndInviteTab gates public link trigger on Doc_Publish and gates ownership transfer on isOwner$", async () => {
    guardState.permissions.Doc_Publish = false;
    live.isOwner$.next(false);

    const { unmount } = renderWithProvider(
      <AccessAndInviteTab
        currentPage={dummyPage}
        workspaceMetadata={dummyWorkspaceMeta}
      />,
    );

    // Without Doc_Publish, trigger must not be rendered interactively
    expect(screen.queryByTestId("share-link-menu-trigger")).toBeNull();

    // Even with Workspace_Administrators_Manage=true, non-owner must NOT see set-as-owner
    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.share-menu.option.permission.can-edit",
      }),
    );
    await waitFor(() => {
      expect(
        screen.getByText("com.myoxus.share-menu.member-management.remove"),
      ).toBeTruthy();
    });
    expect(
      screen.queryByText(
        "com.myoxus.share-menu.member-management.set-as-owner",
      ),
    ).toBeNull();
    unmount();

    // With isOwner$=true, set-as-owner appears; revoking triggers loadMore()
    live.isOwner$.next(true);
    renderWithProvider(
      <AccessAndInviteTab
        currentPage={dummyPage}
        workspaceMetadata={dummyWorkspaceMeta}
      />,
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "com.myoxus.share-menu.option.permission.can-edit",
      }),
    );
    await waitFor(() => {
      expect(
        screen.getByText(
          "com.myoxus.share-menu.member-management.set-as-owner",
        ),
      ).toBeTruthy();
    });
    fireEvent.click(
      screen.getByText("com.myoxus.share-menu.member-management.remove"),
    );
    await waitFor(() => {
      expect(revokeUsersRoleMock).toHaveBeenCalledWith("bob-id");
      expect(loadMoreMock).toHaveBeenCalled();
    });
  });

  test("PrivateLinkCopyFooter copies plain default URL without forcing mode param", () => {
    renderWithProvider(
      <PrivateLinkCopyFooter docId="doc-1" workspaceId="ws-1" />,
    );
    fireEvent.click(screen.getByTestId("share-menu-copy-link-button"));
    expect(onClickCopyLinkMock).toHaveBeenCalledWith();
  });

  test("SharePageButton wires useEnableServer for local workspaces and tracks modal open", async () => {
    const localWorkspace = {
      id: "local-ws",
      meta: { flavour: "local", id: "local-ws" },
    } as unknown as Workspace;

    renderWithProvider(
      <SharePageButton page={dummyPage} workspace={localWorkspace} />,
    );

    fireEvent.click(screen.getByTestId("local-share-menu-button"));
    expect(trackOpenMock).toHaveBeenCalledTimes(1);

    const enableBtn = await screen.findByTestId(
      "share-menu-enable-myoxus-cloud-button",
    );
    fireEvent.click(enableBtn);
    expect(enableServerMock).toHaveBeenCalledWith(localWorkspace, {
      openPageId: "doc-1",
    });
  });
});
