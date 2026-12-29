// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import {
  type Notification,
  NotificationService,
  NotificationType,
} from "@myoxus/core/modules/notification";
import { InvitationService } from "@myoxus/core/modules/server/services/invitation";
import {
  WorkspaceListService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { DashboardNotificationSection } from "@myoxus/core/desktop/pages/workspace/home/notification-views";
import { notify } from "@myoxus/ui-facade";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { NotificationList } from "./index";

afterEach(cleanup);

const jumpToPageComment = vi.hoisted(() => vi.fn());
const jumpToPageBlock = vi.hoisted(() => vi.fn());
const jumpToDatabaseRow = vi.hoisted(() => vi.fn());
const jumpToDocumentReviews = vi.hoisted(() => vi.fn());
const jumpToPage = vi.hoisted(() => vi.fn());
const jumpToWorkspaceSettings = vi.hoisted(() => vi.fn());
const readNotification = vi.hoisted(() => vi.fn(async () => undefined));
const acceptInvite = vi.hoisted(() => vi.fn(async () => true));
const waitForRevalidation = vi.hoisted(() => vi.fn(async () => undefined));

const notification = {
  id: "notification-1",
  type: NotificationType.DatabaseRowReminder,
  level: "Default",
  body: {
    workspaceId: "workspace-1",
    databaseId: "database-1",
    rowId: "row-1",
    state: "Available",
    targetKind: "Task",
    rowTitle: "Current release",
    fieldId: "date-field",
    allDay: false,
    timeZone: "UTC",
    fieldName: "Due",
    scheduledFor: "2026-07-11T09:00:00Z",
  },
  createdAt: "2026-07-11T08:00:00Z",
  updatedAt: "2026-07-11T08:00:00Z",
  read: false,
} as unknown as Notification;

const feed = {
  notifications$: { value: [notification] as Notification[] },
  isLoading$: { value: false },
  error$: { value: null },
  hasMore$: { value: false },
  retain: vi.fn(() => vi.fn()),
  initialize: vi.fn(async () => undefined),
  refresh: vi.fn(),
  loadMore: vi.fn(),
  readNotification,
  readAllNotifications: vi.fn(async () => undefined),
  dispose: vi.fn(),
};
const notificationService = {
  createFeed: vi.fn(
    (_options?: { includeRead?: boolean; types?: NotificationType[] }) => feed,
  ),
  documentTargetExists: vi.fn(async () => true),
};
const workspaceListService = {
  list: {
    workspaces$: {
      value: [{ id: "workspace-1", name: "Alpha workspace" }],
    },
  },
};
const invitationService = {
  acceptInvite,
};
const workspacesService = {
  list: {
    waitForRevalidation,
  },
};

vi.mock(
  "@myoxus/core/components/hooks/myoxus/use-user-preferences",
  async () => {
    const { formatRegionalDate, formatRegionalDateTime, formatRegionalTime } =
      await import("@myoxus/core/modules/i18n/regional-format");
    const preferences = {
      locale: "en-US",
      timezone: "UTC",
      dateFormat: "locale" as const,
      timeFormat: "12-hour" as const,
    };
    return {
      useRegionalFormatters: () => ({
        formatDate: (value: string) => formatRegionalDate(value, preferences),
        formatDateTime: (value: string) =>
          formatRegionalDateTime(value, preferences),
        formatTime: (value: string) => formatRegionalTime(value, preferences),
        preferences,
      }),
    };
  },
);

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  return {
    ...actual,
    useLiveData: (source: { value: unknown }) => source.value,
    useService: (service: unknown) => {
      if (service === NotificationService) return notificationService;
      if (service === WorkspaceListService) return workspaceListService;
      if (service === InvitationService) return invitationService;
      if (service === WorkspacesService) return workspacesService;
      throw new Error(
        `Unexpected notification test service: ${String(service)}`,
      );
    },
  };
});

vi.mock("../hooks/use-navigate-helper", () => ({
  useNavigateHelper: () => ({
    jumpToDatabaseRow,
    jumpToDocumentReviews,
    jumpToPage,
    jumpToPageComment,
    jumpToPageBlock,
    jumpToWorkspaceSettings,
  }),
}));

vi.mock("@myoxus/i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/i18n")>();
  const { createDatabaseTestI18nModule } =
    await import("../../modules/database/test-i18n-mock");
  return { ...actual, ...createDatabaseTestI18nModule() };
});

describe("Database Row reminder notifications", () => {
  afterEach(() => {
    feed.notifications$.value = [notification];
    vi.clearAllMocks();
  });

  test.each([
    {
      name: "date-only Berlin",
      allDay: true,
      state: "Available",
      expected: "Oct 18, 2026",
    },
    {
      name: "timed offset",
      allDay: false,
      state: "Available",
      expected: "Oct 17, 2026, 10:00 PM",
    },
  ])(
    "uses the current Feed date projection for $name",
    ({ allDay, state, expected }) => {
      feed.notifications$.value = [
        {
          ...notification,
          body: {
            ...notification.body,
            state,
            fieldId: state === "Available" ? "date-field" : null,
            targetKind: state === "Available" ? "Task" : null,
            rowTitle: state === "Available" ? "Current release" : null,
            fieldName: state === "Available" ? "Due" : null,
            allDay,
            timeZone: state === "Available" ? "Europe/Berlin" : null,
            scheduledFor:
              state === "Available" ? "2026-10-18T00:00:00+02:00" : null,
          },
        },
      ];
      render(
        <MyoxusUIProvider>
          <NotificationList />
        </MyoxusUIProvider>,
      );
      if (expected) {
        expect(screen.getByText(expected).textContent).toBe(expected);
        expect(
          document.querySelector(
            '[data-myoxus-ui-role="notification-unread-dot"]',
          ),
        ).not.toBeNull();
        fireEvent.click(screen.getByText(/Current release/));
        expect(jumpToDatabaseRow).toHaveBeenCalledWith(
          "workspace-1",
          "database-1",
          "row-1",
        );
        expect(readNotification).toHaveBeenCalledWith("notification-1");
      } else {
        fireEvent.click(
          screen.getByText("This reminder target is no longer available."),
        );
        expect(screen.queryByText(/Current release/)).toBeNull();
        expect(jumpToDatabaseRow).not.toHaveBeenCalled();
        expect(readNotification).not.toHaveBeenCalled();
      }
    },
  );

  test.each(["Unavailable"])(
    "redacts a warm Reminder card after current %s projection without a cached Row fallback",
    (state) => {
      const surface = () => (
        <MyoxusUIProvider>
          <NotificationList />
        </MyoxusUIProvider>
      );
      const rendered = render(surface());
      expect(screen.getByText(/Current release/).textContent).toContain("Due");
      feed.notifications$.value = [
        {
          ...notification,
          body: {
            ...notification.body,
            state,
            targetKind: null,
            rowTitle: null,
            fieldName: null,
            scheduledFor: null,
            allDay: null,
            timeZone: null,
          },
        },
      ];
      rendered.rerender(surface());
      expect(screen.queryByText(/Current release/)).toBeNull();
      expect(screen.queryByText(/Due/)).toBeNull();
      expect(screen.queryByText("Jul 11, 2026, 09:00 AM")).toBeNull();
      fireEvent.click(
        screen.getByText("This reminder target is no longer available."),
      );
      expect(jumpToDatabaseRow).not.toHaveBeenCalled();
      expect(readNotification).not.toHaveBeenCalled();
    },
  );

  test("uses the server-validated Row title and opens the shared Database deep link", () => {
    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    const message = screen.getByText(/Current release/);
    expect(screen.queryByText(/Stale private title/)).toBeNull();
    fireEvent.click(message);
    expect(readNotification).toHaveBeenCalledWith("notification-1");
    expect(jumpToDatabaseRow).toHaveBeenCalledWith(
      "workspace-1",
      "database-1",
      "row-1",
    );
  });

  test("does not leak the payload title when the target is deleted or inaccessible", () => {
    feed.notifications$.value = [
      {
        ...notification,
        body: {
          ...notification.body,
          state: "Unavailable",
          rowTitle: "Stale private title",
          fieldName: "Secret field",
        },
      },
    ];
    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByText("This reminder target is no longer available."),
    ).toBeTruthy();
    expect(screen.queryByText(/Stale private title/)).toBeNull();
    fireEvent.click(
      screen.getByText("This reminder target is no longer available."),
    );
    expect(readNotification).not.toHaveBeenCalled();
    expect(jumpToDatabaseRow).not.toHaveBeenCalled();
  });

  test("does not offer a redundant read action for history entries", () => {
    feed.notifications$.value = [{ ...notification, read: true }];

    const { container } = render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    expect(
      container.querySelector(
        '[data-myoxus-ui-role="button:notification-mark-read"]',
      ),
    ).toBeNull();
  });

  test("adds resolved workspace context for embedded account-wide feeds", () => {
    const { container } = render(
      <MyoxusUIProvider>
        <NotificationList
          feed={feed as never}
          limit={6}
          mode="embedded"
          showHeader={false}
          showWorkspaceContext
        />
      </MyoxusUIProvider>,
    );

    expect(screen.getByText("Alpha workspace")).toBeTruthy();
    expect(
      container.querySelector(
        '[data-myoxus-ui-role="notification-scroll-root"]',
      ),
    ).toBeNull();
  });
});

describe("native Database assignment notifications", () => {
  const assignment = {
    workspaceId: "d5e2d8bf-c0f4-45e6-a776-0ff6a4768b08",
    databaseId: "75af766d-281d-4d3a-9f29-13778a9768c4",
    rowId: "510ee81c-7fa4-4dcb-88f1-414ff777ff39",
    state: "Available",
    targetKind: "Task",
    rowTitle: "Current authorized release",
  };
  afterEach(() => {
    feed.notifications$.value = [notification];
    vi.clearAllMocks();
  });

  test.each([
    { ...assignment, state: "Unavailable", rowTitle: "Stale private title" },
  ])(
    "redacts unavailable, trashed or malformed assignment targets %#",
    (body) => {
      feed.notifications$.value = [
        {
          ...notification,
          type: NotificationType.DatabaseRowAssigned,
          body,
        } as Notification,
      ];
      render(
        <MyoxusUIProvider>
          <NotificationList />
        </MyoxusUIProvider>,
      );
      expect(screen.getByText("Target unavailable").textContent).toBe(
        "Target unavailable",
      );
      expect(
        screen.queryByText(/Stale private title|Current authorized release/),
      ).toBeNull();
      expect(screen.queryByRole("button", { name: "Open task" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Open details" })).toBeNull();
      fireEvent.click(screen.getByText("Target unavailable"));
      expect(jumpToDatabaseRow).not.toHaveBeenCalled();
      expect(readNotification).not.toHaveBeenCalled();
    },
  );

  test("Home Activity requests native assignments and renders their canonical Open Task action", () => {
    const assigned = {
      ...notification,
      type: NotificationType.DatabaseRowAssigned,
      body: assignment,
    };
    notificationService.createFeed.mockImplementationOnce(
      (...args: unknown[]) => {
        const filter = args[0] as { types?: NotificationType[] };
        // The actual feed's server filter must admit this event before the shared
        // Inbox renderer can expose it in the Home Activity preview.
        feed.notifications$.value = filter.types?.includes(
          NotificationType.DatabaseRowAssigned,
        )
          ? [assigned]
          : [];
        return feed;
      },
    );
    render(
      <MyoxusUIProvider>
        <DashboardNotificationSection kind="activity" onOpenInbox={vi.fn()} />
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByText(
        "You were assigned to the task “Current authorized release”.",
      ).textContent,
    ).toContain("Current authorized release");
    fireEvent.click(screen.getByRole("button", { name: "Open task" }));
    expect(jumpToDatabaseRow).toHaveBeenCalledExactlyOnceWith(
      assignment.workspaceId,
      assignment.databaseId,
      assignment.rowId,
    );
    expect(readNotification).toHaveBeenCalledExactlyOnceWith(notification.id);
  });

  test("never infers an assignment from a General notification's assignment-shaped body", () => {
    feed.notifications$.value = [
      { ...notification, type: NotificationType.General, body: assignment },
    ];
    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );
    expect(screen.getByText("Unsupported message").textContent).toBe(
      "Unsupported message",
    );
    expect(screen.queryByText(/Current authorized release/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Open task" })).toBeNull();
    expect(jumpToDatabaseRow).not.toHaveBeenCalled();
  });
});

describe("Workspace content move notifications", () => {
  afterEach(() => {
    feed.notifications$.value = [notification];
    vi.clearAllMocks();
  });

  test("renders the server-projected aggregate without target metadata", () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.WorkspaceContentMoved,
        body: {
          resourceCount: 3,
          resourceKinds: ["Document", "Database"],
          targetWorkspaceName: "Private target name",
        },
      } as unknown as Notification,
    ];

    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByText(/Moved content: 3.*Documents, Databases/),
    ).not.toBeNull();
    expect(screen.queryByText(/Private target name/)).toBeNull();
  });

  test("keeps legacy or redacted payloads useful without an unsafe action", () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.WorkspaceContentMoved,
        body: {},
      } as unknown as Notification,
    ];

    const { container } = render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByText("Content was moved to another workspace."),
    ).not.toBeNull();
    expect(container.querySelector("a")).toBeNull();
  });
});

describe("Canonical comment notification targets", () => {
  afterEach(() => {
    feed.notifications$.value = [notification];
    vi.clearAllMocks();
  });

  test.each([NotificationType.CommentMention])(
    "%s opens the projected document key and comment, then reads the row",
    async (type) => {
      feed.notifications$.value = [
        {
          ...notification,
          type,
          body: {
            workspaceId: "workspace-1",
            commentId: "comment-1",
            docId: "private-internal-id",
            doc: {
              id: "projected-external-key",
              mode: "page",
              title: "Comment target",
            },
            createdByUser: { name: "Comment author" },
          },
        } as unknown as Notification,
      ];
      const { container } = render(
        <MyoxusUIProvider>
          <NotificationList />
        </MyoxusUIProvider>,
      );
      // The native row button is the consuming action, independent of localized text.
      const row = container.querySelector(
        '[data-myoxus-ui-role="notification-item"] button',
      );
      expect(row).not.toBeNull();
      fireEvent.click(row!);
      await waitFor(() =>
        expect(jumpToPageComment).toHaveBeenCalledWith(
          "workspace-1",
          "projected-external-key",
          "comment-1",
          "page",
        ),
      );
      expect(readNotification).toHaveBeenCalledWith("notification-1");
    },
  );

  test("an unavailable comment target has no navigation or private details", () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.CommentMention,
        body: {
          workspaceId: "workspace-1",
          commentId: "comment-1",
          doc: null,
          createdByUser: null,
        },
      } as unknown as Notification,
    ];
    const { container } = render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );
    expect(container.querySelector("a")).toBeNull();
    fireEvent.click(
      container.querySelector('[data-myoxus-ui-role="notification-item"]')!,
    );
    expect(jumpToPageComment).not.toHaveBeenCalled();
  });
});

describe("Document change notifications", () => {
  afterEach(() => {
    feed.notifications$.value = [notification];
    vi.clearAllMocks();
  });

  const change = (body: unknown): Notification =>
    ({
      ...notification,
      type: NotificationType.DocumentChanged,
      body,
    }) as Notification;

  test("shows the latest actor and other actor count and opens the resolved document", async () => {
    feed.notifications$.value = [
      change({
        workspaceId: "workspace-1",
        doc: { id: "external-key", title: "Current title", mode: "page" },
        createdByUser: { name: "Alice" },
        otherActorCount: 2,
      }),
    ];
    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );
    expect(screen.getByText(/2 other people/).textContent).toContain(
      "2 other people",
    );
    expect(screen.getByText("Alice").textContent).toBe("Alice");
    fireEvent.click(screen.getByText("Current title"));
    await waitFor(() =>
      expect(jumpToPageBlock).toHaveBeenCalledWith(
        "workspace-1",
        "external-key",
        "page",
        undefined,
        undefined,
      ),
    );
    expect(readNotification).toHaveBeenCalledWith("notification-1");
  });

  test("shows generic unavailable copy without a stale actor, title or opening action", () => {
    feed.notifications$.value = [
      change({
        workspaceId: "workspace-1",
        doc: null,
        createdByUser: { name: "Stale actor" },
        title: "Stale title",
      }),
    ];
    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );
    const message = screen.getByText(
      "This document update is no longer available.",
    );
    expect(screen.queryByText(/Stale/)).toBeNull();
    fireEvent.click(message);
    expect(jumpToPageBlock).not.toHaveBeenCalled();
    expect(readNotification).not.toHaveBeenCalled();
  });
});

describe("explicit Task change notifications", () => {
  const body = {
    workspaceId: "d5e2d8bf-c0f4-45e6-a776-0ff6a4768b08",
    databaseId: "75af766d-281d-4d3a-9f29-13778a9768c4",
    rowId: "510ee81c-7fa4-4dcb-88f1-414ff777ff39",
    state: "Available",
    targetKind: "Task",
    rowTitle: "Current watched release",
  };
  afterEach(() => {
    feed.notifications$.value = [notification];
    vi.clearAllMocks();
  });
  test("Home Activity admits the native event and opens/reads the current Task without calling it an assignment", () => {
    const changed = {
      ...notification,
      type: NotificationType.DatabaseTaskChanged,
      body,
    };
    notificationService.createFeed.mockImplementationOnce(
      (...args: unknown[]) => {
        const filter = args[0] as { types?: NotificationType[] };
        feed.notifications$.value = filter.types?.includes(
          NotificationType.DatabaseTaskChanged,
        )
          ? [changed]
          : [];
        return feed;
      },
    );
    render(
      <MyoxusUIProvider>
        <DashboardNotificationSection kind="activity" onOpenInbox={vi.fn()} />
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByText("The task “Current watched release” was updated.")
        .textContent,
    ).toBe("The task “Current watched release” was updated.");
    expect(screen.queryByText(/You were assigned/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open task" }));
    expect(jumpToDatabaseRow).toHaveBeenCalledExactlyOnceWith(
      body.workspaceId,
      body.databaseId,
      body.rowId,
    );
    expect(readNotification).toHaveBeenCalledExactlyOnceWith(notification.id);
  });
});

describe("FIX-A2 notification parity and preview panel contract", () => {
  afterEach(() => {
    feed.notifications$.value = [notification];
    vi.clearAllMocks();
  });

  test("deep-links Mention blockId and elementId from body.doc and never marks unread rows selected", async () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.Mention,
        read: false,
        body: {
          workspaceId: "workspace-1",
          createdByUser: { name: "Bob" },
          doc: {
            id: "doc-deep",
            title: "Deep Doc",
            mode: "edgeless",
            blockId: "blk-42",
            elementId: "el-99",
          },
        },
      } as unknown as Notification,
    ];

    const onOpenInbox = vi.fn();
    const { container } = render(
      <MyoxusUIProvider>
        <NotificationList onOpenInbox={onOpenInbox} />
      </MyoxusUIProvider>,
    );

    expect(
      container.querySelector('[data-myoxus-ui-role="notification-panel"]'),
    ).not.toBeNull();
    expect(
      container.querySelector(
        '[data-myoxus-ui-role="notification-panel-viewport"]',
      ),
    ).not.toBeNull();
    expect(
      container.querySelector(
        '[data-myoxus-ui-role="notification-panel-footer"]',
      ),
    ).not.toBeNull();

    const item = container.querySelector(
      '[data-myoxus-ui-role="notification-item"]',
    );
    expect(item?.getAttribute("data-selected")).toBeNull();

    fireEvent.click(screen.getByText("Deep Doc"));
    await waitFor(() =>
      expect(jumpToPageBlock).toHaveBeenCalledWith(
        "workspace-1",
        "doc-deep",
        "edgeless",
        ["blk-42"],
        ["el-99"],
      ),
    );
  });

  test("redacted document updates do not expose stale actor avatars", () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.DocumentChanged,
        body: {
          workspaceId: "workspace-1",
          doc: null,
          createdByUser: {
            name: "Hidden Actor",
            avatarUrl: "https://example.invalid/secret.png",
          },
        },
      } as unknown as Notification,
    ];

    const { container } = render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByText("This document update is no longer available."),
    ).toBeTruthy();
    expect(container.querySelector("img")).toBeNull();
    expect(screen.queryByText(/Hidden Actor/)).toBeNull();
  });

  test("handles ALREADY_IN_SPACE by revalidating workspaces before markRead, and reports other errors directly", async () => {
    const errorSpy = vi.spyOn(notify, "error").mockImplementation(() => "");
    const inviteNotification = {
      ...notification,
      type: NotificationType.Invitation,
      body: {
        inviteId: "inv-1",
        createdByUser: { name: "Ada" },
        workspace: { id: "ws-inv", name: "Team Space" },
      },
    } as unknown as Notification;
    feed.notifications$.value = [inviteNotification];

    acceptInvite.mockRejectedValueOnce(
      new UserFriendlyError({
        code: "ALREADY_IN_SPACE",
        message: "Already joined",
        name: "ALREADY_IN_SPACE",
        status: 400,
        type: "ALREADY_IN_SPACE",
      }),
    );

    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Accept & Join" }));
    await waitFor(() => {
      expect(waitForRevalidation).toHaveBeenCalledTimes(1);
      expect(readNotification).toHaveBeenCalledWith("notification-1");
    });
    expect(screen.getByText("You joined the workspace")).toBeTruthy();
    expect(errorSpy).not.toHaveBeenCalled();

    cleanup();
    acceptInvite.mockRejectedValueOnce(new Error("Server busy"));
    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Accept & Join" }));
    await waitFor(() => expect(errorSpy).toHaveBeenCalledTimes(1));
    expect(errorSpy.mock.calls[0]?.[0]).toBeInstanceOf(UserFriendlyError);
    errorSpy.mockRestore();
  });

  test("marks inactive workspace entities and hides invitation controls when workspace is missing", () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.Invitation,
        body: {
          inviteId: "inv-2",
          workspaceId: "deleted-ws",
          workspace: null,
          createdByUser: null,
        },
      } as unknown as Notification,
    ];

    const { container } = render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    expect(screen.queryByRole("button", { name: "Accept" })).toBeNull();
    const inactiveEntities = container.querySelectorAll(
      '[data-myoxus-ui-role="notification-panel-entity"][data-inactive="true"]',
    );
    expect(inactiveEntities.length).toBeGreaterThanOrEqual(2);
  });
});

describe("Access-change, shared-document, and general notifications", () => {
  afterEach(() => {
    feed.notifications$.value = [notification];
    vi.clearAllMocks();
  });

  test("renders DocumentShared notifications and opens the shared document", async () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.DocumentShared,
        body: {
          workspaceId: "ws-shared",
          docId: "doc-shared-1",
          workspace: { id: "ws-shared", name: "Engineering" },
          createdByUser: { name: "Ada" },
        },
      } as unknown as Notification,
    ];

    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    const row = screen.getByText(/shared a document with you in/i);
    expect(row.textContent).toContain("Ada");
    expect(row.textContent).toContain("Engineering");

    fireEvent.click(row);
    await waitFor(() => {
      expect(jumpToPageBlock).toHaveBeenCalledWith(
        "ws-shared",
        "doc-shared-1",
        "page",
        undefined,
        undefined,
      );
      expect(readNotification).toHaveBeenCalledWith("notification-1");
    });
  });

  test("renders MemberRemoved notifications without unsafe workspace navigation", () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.MemberRemoved,
        body: {
          workspaceId: "ws-removed",
          workspace: { id: "ws-removed", name: "Archive Space" },
        },
      } as unknown as Notification,
    ];

    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    const message = screen.getByText(/You were removed from/i);
    expect(message.textContent).toContain("Archive Space");
    fireEvent.click(message);
    expect(jumpToPage).not.toHaveBeenCalled();
    expect(jumpToWorkspaceSettings).not.toHaveBeenCalled();
  });

  test("renders RoleChanged notifications with localized role and links to workspace members", async () => {
    feed.notifications$.value = [
      {
        ...notification,
        type: NotificationType.RoleChanged,
        body: {
          workspaceId: "ws-role",
          workspace: { id: "ws-role", name: "Product" },
          role: "Admin",
        },
      } as unknown as Notification,
    ];

    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    const message = screen.getByText(/was changed to Admin/i);
    expect(message.textContent).toContain("Product");
    fireEvent.click(message);
    await waitFor(() => {
      expect(jumpToWorkspaceSettings).toHaveBeenCalledWith(
        "ws-role",
        "workspace:members",
      );
      expect(readNotification).toHaveBeenCalledWith("notification-1");
    });
  });

  test("renders structured General and member_added notifications cleanly", async () => {
    feed.notifications$.value = [
      {
        ...notification,
        id: "gen-1",
        type: NotificationType.General,
        body: {
          action: "admin_added",
          notificationType: "member_added",
          workspaceId: "ws-added",
          workspace: { id: "ws-added", name: "Operations" },
          createdByUser: { name: "Grace" },
        },
      } as unknown as Notification,
      {
        ...notification,
        id: "gen-2",
        type: NotificationType.General,
        body: {
          title: "Scheduled maintenance",
          message: "Brief restart at 02:00 UTC.",
        },
      } as unknown as Notification,
    ];

    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    const addedMessage = screen.getByText(/added you to/i);
    expect(addedMessage.textContent).toContain("Grace");
    expect(addedMessage.textContent).toContain("Operations");
    expect(screen.getByText(/Scheduled maintenance/)).not.toBeNull();
    expect(screen.getByText(/Brief restart at 02:00 UTC/)).not.toBeNull();
    expect(screen.queryByText("Unsupported message")).toBeNull();

    fireEvent.click(addedMessage);
    await waitFor(() => {
      expect(jumpToPage).toHaveBeenCalledWith("ws-added", "home");
      expect(readNotification).toHaveBeenCalledWith("gen-1");
    });
  });

  test("DashboardNotificationSection requests full Activity and Reminders feed types", () => {
    render(
      <MyoxusUIProvider>
        <DashboardNotificationSection kind="activity" onOpenInbox={vi.fn()} />
        <DashboardNotificationSection kind="reminders" onOpenInbox={vi.fn()} />
      </MyoxusUIProvider>,
    );

    const activityCall = notificationService.createFeed.mock.calls.find(
      ([opts]) => opts?.includeRead === false,
    )?.[0];
    const remindersCall = notificationService.createFeed.mock.calls.find(
      ([opts]) => opts?.includeRead === true,
    )?.[0];

    expect(activityCall?.types).toEqual(
      expect.arrayContaining([
        NotificationType.CalendarProtocolReady,
        NotificationType.Comment,
        NotificationType.CommentReply,
        NotificationType.WorkspaceContentMoved,
        NotificationType.DocumentShared,
        NotificationType.DocumentReviewRequested,
        NotificationType.DocumentReviewApproved,
        NotificationType.DocumentReviewChangesRequested,
        NotificationType.DocumentReviewAttentionRequired,
      ]),
    );
    expect(remindersCall?.types).toEqual(
      expect.arrayContaining([
        NotificationType.DatabaseRowReminder,
        NotificationType.CalendarReminder,
        NotificationType.DocumentReviewReminder,
      ]),
    );
  });

  test("renders CalendarProtocolReady notifications and deep-links to protocolExternalId", async () => {
    feed.notifications$.value = [
      {
        ...notification,
        id: "protocol-ready-1",
        type: NotificationType.CalendarProtocolReady,
        body: {
          workspaceId: "ws-cal",
          eventId: "evt-1",
          protocolExternalId: "proto-doc-42",
          eventTitle: "Weekly Architecture Sync",
          startsAt: "2026-07-15T10:00:00Z",
        },
      } as unknown as Notification,
    ];

    render(
      <MyoxusUIProvider>
        <NotificationList />
      </MyoxusUIProvider>,
    );

    const message = screen.getByText(
      /Meeting protocol ready for “Weekly Architecture Sync”/i,
    );
    expect(screen.queryByText("Unsupported message")).toBeNull();

    fireEvent.click(message);
    await waitFor(() => {
      expect(jumpToPageBlock).toHaveBeenCalledWith(
        "ws-cal",
        "proto-doc-42",
        "page",
        undefined,
        undefined,
      );
      expect(readNotification).toHaveBeenCalledWith("protocol-ready-1");
    });
  });

  test.each([
    {
      type: NotificationType.DocumentReviewRequested,
      expected: /requested your review of/i,
      detail: /Check section 2/,
      note: "Check section 2",
    },
    {
      type: NotificationType.DocumentReviewReminder,
      expected: /Reminder: review of.*due by/i,
      detail: null,
      note: null,
    },
    {
      type: NotificationType.DocumentReviewApproved,
      expected: /approved/i,
      detail: /Check section 2/,
      note: "Check section 2",
    },
    {
      type: NotificationType.DocumentReviewChangesRequested,
      expected: /requested changes on/i,
      detail: /Check section 2/,
      note: "Check section 2",
    },
    {
      type: NotificationType.DocumentReviewAttentionRequired,
      expected: /requires attention/i,
      detail: /Document changed during review/i,
      note: null,
    },
  ])(
    "renders $type notifications and deep-links to the target document",
    async ({ type, expected, detail, note }) => {
      feed.notifications$.value = [
        {
          ...notification,
          id: `review-${type}`,
          type,
          body: {
            workspaceId: "ws-review",
            runId: "run-1",
            deadlineAt: "2026-07-15T10:00:00Z",
            reasonCode:
              type === NotificationType.DocumentReviewAttentionRequired
                ? "DOCUMENT_REVIEW_SOURCE_CHANGED"
                : null,
            note,
            doc: {
              id: "doc-review-1",
              title: "Security Policy",
              mode: "page",
            },
            createdByUser: { name: "Alice" },
          },
        } as unknown as Notification,
      ];

      render(
        <MyoxusUIProvider>
          <NotificationList />
        </MyoxusUIProvider>,
      );

      const message = screen.getByText(expected);
      if (detail) {
        expect(screen.getByText(detail)).not.toBeNull();
      }
      expect(screen.queryByText("Unsupported message")).toBeNull();

      fireEvent.click(message);
      await waitFor(() => {
        expect(jumpToPageBlock).toHaveBeenCalledWith(
          "ws-review",
          "doc-review-1",
          "page",
          undefined,
          undefined,
        );
        expect(readNotification).toHaveBeenCalledWith(`review-${type}`);
      });
    },
  );

  test.each([
    {
      name: "AttentionRequired with inaccessible doc falls back to Review Hub without leaking details",
      type: NotificationType.DocumentReviewAttentionRequired,
      body: {
        workspaceId: "ws-review",
        reasonCode: "DOCUMENT_REVIEW_STOPPED",
        note: "Private note",
        doc: null,
        createdByUser: { name: "Hidden Actor" },
      },
      expected: /A document review requires attention/i,
      expectedDetail: /Document review was cancelled/i,
      expectsHubNav: true,
    },
    {
      name: "non-attention review with inaccessible doc redacts without navigation",
      type: NotificationType.DocumentReviewRequested,
      body: {
        workspaceId: "ws-review",
        note: "Private note",
        doc: null,
        createdByUser: { name: "Hidden Actor" },
      },
      expected: /Target unavailable/i,
      expectedDetail: null,
      expectsHubNav: false,
    },
    {
      name: "AttentionRequired with revoked workspace redacts without navigation",
      type: NotificationType.DocumentReviewAttentionRequired,
      body: {},
      expected: /Target unavailable/i,
      expectedDetail: null,
      expectsHubNav: false,
    },
  ])(
    "enforces redaction and fallback navigation: $name",
    async ({ type, body, expected, expectedDetail, expectsHubNav }) => {
      feed.notifications$.value = [
        {
          ...notification,
          id: "review-redacted",
          type,
          body,
        } as unknown as Notification,
      ];

      render(
        <MyoxusUIProvider>
          <NotificationList />
        </MyoxusUIProvider>,
      );

      const row = screen.getByText(expected);
      if (expectedDetail) {
        expect(screen.getByText(expectedDetail)).not.toBeNull();
      }
      expect(screen.queryByText(/Private note/)).toBeNull();
      expect(screen.queryByText(/Hidden Actor/)).toBeNull();

      fireEvent.click(row);
      if (expectsHubNav) {
        await waitFor(() => {
          expect(jumpToDocumentReviews).toHaveBeenCalledWith("ws-review");
          expect(readNotification).toHaveBeenCalledWith("review-redacted");
        });
      } else {
        expect(jumpToDocumentReviews).not.toHaveBeenCalled();
        expect(jumpToPageBlock).not.toHaveBeenCalled();
      }
    },
  );

  test("renders regional clock time, unread dot only on unread items, and route-mode framing", () => {
    feed.notifications$.value = [
      {
        ...notification,
        id: "route-unread",
        read: false,
        type: NotificationType.General,
        createdAt: "2026-07-11T08:00:00Z",
        body: {
          title: "Unread update",
          message: "Proton VPN · Regulärer Zugang",
        },
      } as unknown as Notification,
      {
        ...notification,
        id: "route-read",
        read: true,
        type: NotificationType.General,
        createdAt: "2026-07-11T09:30:00Z",
        body: {
          title: "Read update",
          message: "Archived note",
        },
      } as unknown as Notification,
    ];

    render(
      <MyoxusUIProvider>
        <NotificationList mode="route" />
      </MyoxusUIProvider>,
    );

    expect(
      document.querySelectorAll(
        '[data-myoxus-ui-role="notification-unread-dot"]',
      ),
    ).toHaveLength(1);
    expect(document.body.textContent).toContain("· 08:00 AM");
    expect(document.body.textContent).toContain("· 09:30 AM");
    expect(
      document.querySelectorAll(".mantine-Divider-root").length,
    ).toBeGreaterThanOrEqual(1);
  });
});
