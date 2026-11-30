// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import type { DocComment } from "@myoxus/core/modules/comment/types";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

vi.mock("@myoxus/i18n", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  return {
    ...actual,
    i18nTime: () => "just now",
    useI18n: () =>
      new Proxy(
        {},
        {
          get: (_target, key: string) => () => key,
        },
      ),
  };
});

const guardPermissions = vi.hoisted(() => ({
  Doc_Comments_Create: true,
  Doc_Comments_Delete: false,
  Doc_Comments_Resolve: true,
}));

const openConfirmModal = vi.hoisted(() => vi.fn());
const openDoc = vi.hoisted(() => vi.fn());

const entityMock = vi.hoisted(() => ({
  comments$: null as unknown as LiveData<DocComment[]>,
  commentsInEditor$: null as unknown as LiveData<string[]>,
  loading$: null as unknown as LiveData<boolean>,
  pendingComment$: null as unknown as LiveData<unknown>,
  pendingReply$: null as unknown as LiveData<unknown>,
  editingDraft$: null as unknown as LiveData<unknown>,
  commentHighlighted$: null as unknown as LiveData<string | null>,
  docMode$: null as unknown as LiveData<"page" | "edgeless">,
  start: vi.fn(),
  stop: vi.fn(),
  highlightComment: vi.fn(),
  dismissDraftComment: vi.fn(),
  dismissDraftReply: vi.fn(),
  dismissDraftEditing: vi.fn(),
  addReply: vi.fn(async (_commentId?: string) => undefined),
  startEdit: vi.fn(async () => undefined),
  commitComment: vi.fn(async () => undefined),
  commitReply: vi.fn(async () => undefined),
  commitEditing: vi.fn(async () => undefined),
  deleteComment: vi.fn(async () => undefined),
  deleteReply: vi.fn(async () => undefined),
  resolveComment: vi.fn(async () => undefined),
}));

const account$ = new LiveData<{
  id: string;
  label: string;
  email: string;
  avatar?: string;
} | null>({
  id: "user-admin",
  label: "Admin",
  email: "admin@myoxus.local",
});

const services = {
  DocService: { doc: { id: "doc-1", virgultumDoc: {} } },
  WorkspaceService: { workspace: { id: "ws-1" } },
  ServerService: { server: { baseUrl: "https://myoxus.example/app" } },
  AuthService: { session: { account$ } },
  DocCommentManagerService: {
    get: () => ({ obj: entityMock, release: vi.fn() }),
  },
  CommentPanelService: {
    watchForPendingComments: () => vi.fn(),
  },
  WorkbenchService: {
    workbench: {
      openDoc,
      basename$: new LiveData("/workspace/ws-1"),
    },
  },
};

vi.mock("@myoxus/core/components/guard/use-guard", () => ({
  useGuard: (action: keyof typeof guardPermissions) =>
    Boolean(guardPermissions[action]),
}));

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  return {
    ...actual,
    useService: (svc: { name: string }) => {
      const hit = services[svc.name as keyof typeof services];
      if (!hit) throw new Error(`Missing service mock: ${svc.name}`);
      return hit;
    },
    useServiceOptional: (svc: { name: string }) =>
      services[svc.name as keyof typeof services],
  };
});

vi.mock("@myoxus/ui-facade", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/ui-facade")>();
  return {
    ...actual,
    useConfirmModal: () => ({ openConfirmModal }),
  };
});

vi.mock("../comment-editor", () => ({
  CommentEditor: ({ readonly }: { readonly?: boolean }) => (
    <div data-testid={readonly ? "readonly-editor" : "editable-editor"} />
  ),
}));

import { CommentSidebar } from "./comment-panel";
import { selectVisibleThreads } from "./use-comment-threads";

const otherUsersThread: DocComment = {
  id: "thread-1",
  user: {
    id: "user-author",
    name: "Author",
    email: "author@myoxus.local",
    avatarUrl: null,
  },
  createdAt: 2000,
  updatedAt: 2000,
  resolved: false,
  mentions: [],
  content: {
    mode: "page",
    snapshot: {} as never,
    preview: "Hello world",
  },
  replies: [],
};

describe("CommentSidebar RBAC, resolved read-only, and filters (FIX-A3)", () => {
  beforeEach(() => {
    entityMock.comments$ = new LiveData<DocComment[]>([otherUsersThread]);
    entityMock.commentsInEditor$ = new LiveData<string[]>([]);
    entityMock.loading$ = new LiveData(false);
    entityMock.pendingComment$ = new LiveData<unknown>(null);
    entityMock.pendingReply$ = new LiveData<unknown>(null);
    entityMock.editingDraft$ = new LiveData<unknown>(null);
    entityMock.commentHighlighted$ = new LiveData<string | null>(null);
    entityMock.docMode$ = new LiveData<"page" | "edgeless">("page");
    guardPermissions.Doc_Comments_Create = true;
    guardPermissions.Doc_Comments_Delete = false;
    guardPermissions.Doc_Comments_Resolve = true;
    vi.clearAllMocks();
  });

  afterEach(cleanup);

  test("selectVisibleThreads filters onlyMine replies and sorts newest-first", () => {
    const older: DocComment = {
      ...otherUsersThread,
      id: "older",
      createdAt: 1000,
      replies: [
        {
          id: "r-other",
          commentId: "older",
          user: {
            id: "someone-else",
            name: "Other",
            email: "other@myoxus.local",
            avatarUrl: null,
          },
          createdAt: 1100,
          updatedAt: 1100,
          mentions: [],
          content: { snapshot: {} as never },
        },
        {
          id: "r-mine",
          commentId: "older",
          user: {
            id: "user-admin",
            name: "Admin",
            email: "admin@myoxus.local",
            avatarUrl: null,
          },
          createdAt: 1200,
          updatedAt: 1200,
          mentions: [],
          content: { snapshot: {} as never },
        },
      ],
    };
    const newer: DocComment = {
      ...otherUsersThread,
      id: "newer",
      user: {
        id: "user-admin",
        name: "Admin",
        email: "admin@myoxus.local",
        avatarUrl: null,
      },
      createdAt: 3000,
      replies: [],
    };
    const visible = selectVisibleThreads(
      [older, newer],
      { showResolved: false, onlyMine: true, onlyCurrentMode: false },
      "user-admin",
      "page",
    );
    expect(visible.map((t) => t.id)).toEqual(["newer", "older"]);
    expect(visible[1]?.replies?.map((r) => r.id)).toEqual(["r-mine"]);
  });

  test("hides resolve, reply, and pending composer for read-only users and renders no duplicate heading", () => {
    guardPermissions.Doc_Comments_Create = false;
    guardPermissions.Doc_Comments_Delete = false;
    guardPermissions.Doc_Comments_Resolve = false;
    entityMock.pendingComment$.next({ id: "p-1", doc: {}, attachments: [] });

    const { container } = render(
      <MyoxusUIProvider>
        <CommentSidebar />
      </MyoxusUIProvider>,
    );

    expect(
      container.querySelector('[data-myoxus-ui-role="comment-sidebar-title"]'),
    ).toBeNull();
    expect(
      container.querySelector('[data-myoxus-ui-role="comment-pending-card"]'),
    ).toBeNull();
    expect(screen.queryByTestId("comment-resolve-thread-1")).toBeNull();
    expect(screen.queryByTestId("comment-reply-trigger-thread-1")).toBeNull();
  });

  test("allows non-author admin with Doc_Comments_Delete to delete another user's comment", async () => {
    guardPermissions.Doc_Comments_Create = true;
    guardPermissions.Doc_Comments_Delete = true;
    guardPermissions.Doc_Comments_Resolve = true;

    render(
      <MyoxusUIProvider>
        <CommentSidebar />
      </MyoxusUIProvider>,
    );

    const resolveBtn = screen.getByTestId("comment-resolve-thread-1");
    expect(resolveBtn.getAttribute("aria-label")).toBe("Complete");

    fireEvent.click(screen.getByTestId("comment-menu-thread-1"));
    const deleteItem = await screen.findByText("Delete");
    fireEvent.click(deleteItem);
    expect(openConfirmModal).toHaveBeenCalledTimes(1);
  });

  test("enforces resolved threads as read-only and ignores defaultPrevented Escape", async () => {
    entityMock.comments$.next([{ ...otherUsersThread, resolved: true }]);
    entityMock.pendingReply$.next({
      id: "draft-r1",
      commentId: "thread-1",
      doc: {},
      attachments: [],
    });

    render(
      <MyoxusUIProvider>
        <CommentSidebar />
      </MyoxusUIProvider>,
    );

    expect(entityMock.dismissDraftReply).not.toHaveBeenCalled();

    // Open filter and enable showResolved so resolved thread mounts and enforces read-only.
    fireEvent.click(screen.getByTestId("comment-filter-trigger"));
    fireEvent.click(
      await screen.findByText("com.myoxus.comment.filter.show-resolved"),
    );
    expect(entityMock.dismissDraftReply).toHaveBeenCalled();
    expect(screen.queryByTestId("comment-reply-trigger-thread-1")).toBeNull();

    // defaultPrevented Escape inside nested popover must not dismiss drafts.
    entityMock.dismissDraftReply.mockClear();
    const esc = new KeyboardEvent("keydown", {
      key: "Escape",
      cancelable: true,
    });
    esc.preventDefault();
    window.dispatchEvent(esc);
    expect(entityMock.dismissDraftReply).not.toHaveBeenCalled();
  });

  test("keeps reply composer open on unhighlighted thread and allows cancel on highlighted thread", async () => {
    guardPermissions.Doc_Comments_Create = true;
    entityMock.addReply.mockImplementation(async (commentId?: string) => {
      entityMock.pendingReply$.next({
        id: "draft-r-open",
        commentId: commentId ?? "thread-1",
        doc: {},
        attachments: [],
      });
    });
    entityMock.dismissDraftReply.mockImplementation(() => {
      entityMock.pendingReply$.next(null);
    });

    render(
      <MyoxusUIProvider>
        <CommentSidebar />
      </MyoxusUIProvider>,
    );

    // Clicking Reply on an unhighlighted thread must open and retain the reply composer.
    fireEvent.click(screen.getByTestId("comment-reply-trigger-thread-1"));
    expect(entityMock.addReply).toHaveBeenCalledWith("thread-1", undefined);
    expect(entityMock.dismissDraftReply).not.toHaveBeenCalled();
    expect(await screen.findByTestId("editable-editor")).toBeTruthy();

    // Highlighting the thread and cancelling the reply must dismiss without immediately re-spawning.
    entityMock.addReply.mockClear();
    entityMock.commentHighlighted$.next("thread-1");
    entityMock.dismissDraftReply();
    expect(entityMock.pendingReply$.value).toBeNull();
    expect(entityMock.addReply).not.toHaveBeenCalled();
  });
});
