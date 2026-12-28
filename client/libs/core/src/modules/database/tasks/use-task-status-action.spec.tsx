// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { SWRConfigProvider } from "@myoxus/core/components/providers/swr-config-provider";
import { GuardService } from "@myoxus/core/modules/permissions";
import { GraphQLService } from "@myoxus/core/modules/server/services/graphql";
import { WorkspaceServerService } from "@myoxus/core/modules/server/services/workspace-server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  DatabaseFieldKind,
  DatabaseManagedSchemaReadiness,
  DatabaseProfileKind,
  DatabaseStatusGroup,
  DatabaseTaskLifecycle,
  DocumentReviewTaskRole,
  ServerDeploymentType,
  databaseRowQuery,
  databaseSchemaQuery,
  updateDatabaseCellValueMutation,
} from "@myoxus/graphql";
import { type FrameworkProvider, FrameworkRoot, LiveData } from "@myoxus/infra";
import { Checkbox } from "@myoxus/ui-facade";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, test, vi } from "vitest";

import { DatabaseConflictProvider } from "../presence";
import {
  resolveTaskPriorityColorRole,
  resolveTaskStatusColorRole,
} from "../presentation/task-labels";
import { presentTaskDue } from "./due";
import { TaskKanban } from "./task-kanban";
import { TaskStatusPill } from "./task-status-pill";
import { useTaskStatusAction } from "./use-task-status-action";
import type { WorkspaceTaskPage } from "./use-workspace-task-board";

vi.mock("@myoxus/i18n", async () => {
  const { createDatabaseTestI18nModule } = await import("../test-i18n-mock");
  return createDatabaseTestI18nModule();
});

afterEach(cleanup);

const STATUS_FIELD_ID = "field-task-status";
const TIMESTAMP = "2026-01-01T12:00:00.000Z";

function canonicalSchemaResponse(workspaceId: string, databaseId: string) {
  return {
    workspace: {
      database: {
        database: {
          id: databaseId,
          workspaceId,
          title: "Tasks",
          profileKind: DatabaseProfileKind.Project,
          deletedAt: null,
          editRevision: 1,
        },
        managedSchema: {
          readiness: DatabaseManagedSchemaReadiness.Ready,
          reasonCode: null,
          taskBindings: [{ roleKey: "task.status", fieldId: STATUS_FIELD_ID }],
        },
        fields: [
          {
            id: STATUS_FIELD_ID,
            name: "Status",
            fieldType: DatabaseFieldKind.Status,
            required: false,
            position: 0,
            editRevision: 1,
            createdAt: TIMESTAMP,
            updatedAt: TIMESTAMP,
            config: {
              kind: DatabaseFieldKind.Status,
              status: {
                defaultOptionId: "status.todo",
                options: [
                  {
                    id: "status.todo",
                    name: "Todo",
                    colorRole: "database.status.todo",
                    group: DatabaseStatusGroup.NotStarted,
                    position: 0,
                  },
                  {
                    id: "status.in_progress",
                    name: "In progress",
                    colorRole: "database.status.inProgress",
                    group: DatabaseStatusGroup.Active,
                    position: 1,
                  },
                  {
                    id: "status.done",
                    name: "Done",
                    colorRole: "database.status.done",
                    group: DatabaseStatusGroup.Complete,
                    position: 2,
                  },
                ],
              },
            },
          },
        ],
      },
    },
  };
}

function canonicalRowResponse(
  databaseId: string,
  rowId: string,
  statusId: string,
  cellRevision: number,
) {
  return {
    workspace: {
      databaseRow: {
        redacted: false,
        row: {
          id: rowId,
          databaseId,
          rowKind: "task",
          title: "Ship optimistic tasks",
          deletedAt: null,
          editRevision: 1,
        },
        cells: [
          {
            fieldId: STATUS_FIELD_ID,
            fieldType: DatabaseFieldKind.Status,
            editRevision: cellRevision,
            value: {
              kind: DatabaseFieldKind.Status,
              status: statusId,
            },
          },
        ],
        cellRevisions: [
          {
            rowId,
            fieldId: STATUS_FIELD_ID,
            editRevision: cellRevision,
            hasValue: true,
          },
        ],
      },
    },
  };
}

function createHarness(gql: ReturnType<typeof vi.fn>) {
  const account$ = new LiveData({ id: "actor-a" });
  const workspace = { id: "workspace-1", flavour: "myoxus-cloud" };
  const server = {
    id: "server-1",
    baseUrl: "https://example.test",
    account$,
    config$: new LiveData({ type: ServerDeploymentType.Standalone }),
    gql,
  };
  const workspaceServerService = { server, server$: new LiveData(server) };
  const framework = {
    get(token: unknown) {
      if (token === GraphQLService) return { gql };
      if (token === WorkspaceServerService) return workspaceServerService;
      if (token === WorkspaceService) return { workspace };
      if (token === GuardService) return { can$: () => new LiveData(true) };
      throw new Error(`Unexpected service ${String(token)}`);
    },
  } as unknown as FrameworkProvider;
  return { account$, framework, workspace };
}

const samplePage: WorkspaceTaskPage = {
  coverageComplete: true,
  nextCursor: null,
  projectCount: 1,
  totalCount: 1,
  unavailableProjects: [],
  statusOptions: [
    {
      id: "status.todo",
      name: "Todo",
      colorRole: "database.status.todo",
      group: DatabaseStatusGroup.NotStarted,
      position: 0,
    },
    {
      id: "status.in_progress",
      name: "In progress",
      colorRole: "database.status.inProgress",
      group: DatabaseStatusGroup.Active,
      position: 1,
    },
    {
      id: "status.done",
      name: "Done",
      colorRole: "database.status.done",
      group: DatabaseStatusGroup.Complete,
      position: 2,
    },
  ],
  rows: [
    {
      assignees: [],
      blockers: null,
      canEdit: true,
      databaseId: "db-1",
      deletedAt: null,
      descriptionPreview: null,
      due: null,
      editRevision: 1,
      hasAssignees: false,
      hasDependencies: false,
      activeDocumentReviewRunId: null,
      documentReviewRole: null,
      hasDue: false,
      hasPriority: false,
      isSubtask: false,
      priority: null,
      projectTitle: "Tasks",
      rowId: "row-1",
      workspaceId: "workspace-1",
      status: {
        id: "status.todo",
        name: "Todo",
        colorRole: "database.status.todo",
        group: DatabaseStatusGroup.NotStarted,
        position: 0,
      },
      title: "Ship optimistic tasks",
      updatedAt: TIMESTAMP,
    },
  ],
};

describe("useTaskStatusAction optimistic feedback", () => {
  test("reflects list completion and TaskKanban column move immediately, preserves canonical readback/Undo, and rolls back on failure, conflict, or actor change", async () => {
    let resolveMutation!: (value: unknown) => void;
    let rejectMutation!: (error: unknown) => void;
    let currentCellRevision = 5;

    const gql = vi.fn(({ query }) => {
      if (query === databaseSchemaQuery) {
        return Promise.resolve(canonicalSchemaResponse("workspace-1", "db-1"));
      }
      if (query === databaseRowQuery) {
        return Promise.resolve(
          canonicalRowResponse(
            "db-1",
            "row-1",
            "status.todo",
            currentCellRevision,
          ),
        );
      }
      if (query === updateDatabaseCellValueMutation) {
        return new Promise((resolve, reject) => {
          resolveMutation = resolve;
          rejectMutation = reject;
        });
      }
      return Promise.resolve({});
    });

    const onChanged = vi.fn(async () => {});
    const { account$, framework } = createHarness(gql);
    let latestAction!: ReturnType<typeof useTaskStatusAction>;

    function TaskStatusHarness() {
      const statusAction = useTaskStatusAction(onChanged);
      latestAction = statusAction;
      const row = samplePage.rows[0]!;
      const optimisticMatch =
        statusAction.pending &&
        statusAction.optimisticTarget?.databaseId === row.databaseId &&
        statusAction.optimisticTarget?.rowId === row.rowId
          ? statusAction.optimisticTarget
          : null;
      const complete = optimisticMatch
        ? typeof optimisticMatch.selection === "boolean"
          ? optimisticMatch.selection
          : samplePage.statusOptions.find(
              (option) => option.id === optimisticMatch.selection,
            )?.group === DatabaseStatusGroup.Complete
        : row.status?.group === DatabaseStatusGroup.Complete;

      return (
        <>
          <Checkbox
            aria-label="Complete task"
            checked={complete}
            disabled={Boolean(statusAction.pending || statusAction.uncertain)}
            onChange={() => void statusAction.change(row, !complete)}
          />
          <TaskKanban
            page={samplePage}
            timeZone="UTC"
            display={{
              project: true,
              description: true,
              assignees: false,
              priority: false,
            }}
            onOpenTask={() => undefined}
            statusAction={statusAction}
          />
        </>
      );
    }

    render(
      <FrameworkRoot framework={framework}>
        <SWRConfigProvider>
          <MyoxusUIProvider env="test">
            <DatabaseConflictProvider>
              <TaskStatusHarness />
            </DatabaseConflictProvider>
          </MyoxusUIProvider>
        </SWRConfigProvider>
      </FrameworkRoot>,
    );

    const checkbox = screen.getByRole("checkbox", {
      name: "Complete task",
    }) as HTMLInputElement;
    expect(checkbox.checked).toBe(false);

    // 1. Clicking completion flips checkbox immediately before mutation settles, then rolls back on rejection.
    fireEvent.click(checkbox);
    expect(checkbox.checked).toBe(true);
    expect(latestAction.optimisticTarget).toEqual({
      databaseId: "db-1",
      rowId: "row-1",
      selection: true,
    });
    await waitFor(() =>
      expect(gql).toHaveBeenCalledWith(
        expect.objectContaining({
          query: updateDatabaseCellValueMutation,
          variables: {
            input: expect.objectContaining({
              expectedEditRevision: 5,
              value: { status: "status.done" },
            }),
          },
        }),
      ),
    );
    await act(async () => {
      rejectMutation({ extensions: { code: "MIX_DATABASE_FORBIDDEN" } });
      await Promise.resolve();
    });
    await waitFor(() => expect(checkbox.checked).toBe(false));
    expect(latestAction.optimisticTarget).toBeNull();

    // 2. TaskKanban projects card into target column immediately while pending, then rolls back on conflict.
    const columnCardIds = (columnIndex: number) => {
      const columns = document.querySelectorAll<HTMLElement>(
        "[data-myoxus-ui-role='kanban-column']",
      );
      const column = columns[columnIndex];
      expect(column).toBeDefined();
      return within(column!)
        .queryAllByTestId("task-kanban-card")
        .map((card) => card.getAttribute("data-row-id"));
    };
    expect(columnCardIds(0)).toContain("row-1");
    expect(columnCardIds(1)).not.toContain("row-1");

    const movePromise = act(async () => {
      void latestAction.change(samplePage.rows[0]!, "status.in_progress");
    });
    await movePromise;
    expect(columnCardIds(1)).toContain("row-1");
    expect(columnCardIds(0)).not.toContain("row-1");

    await waitFor(() =>
      expect(
        gql.mock.calls.filter(
          ([request]) => request.query === updateDatabaseCellValueMutation,
        ),
      ).toHaveLength(2),
    );
    await act(async () => {
      rejectMutation({ extensions: { code: "MIX_DATABASE_CELL_CONFLICT" } });
      await Promise.resolve();
    });
    await waitFor(() => expect(columnCardIds(0)).toContain("row-1"));
    expect(columnCardIds(1)).not.toContain("row-1");

    // Recover uncertain conflict state and verify actor change resets optimisticTarget synchronously.
    await act(async () => {
      account$.next({ id: "actor-b" });
    });
    expect(latestAction.uncertain).toBeNull();

    act(() => {
      void latestAction.change(samplePage.rows[0]!, true);
    });
    expect(latestAction.optimisticTarget).toEqual({
      databaseId: "db-1",
      rowId: "row-1",
      selection: true,
    });

    await act(async () => {
      account$.next({ id: "actor-c" });
    });
    expect(latestAction.optimisticTarget).toBeNull();
    expect(checkbox.checked).toBe(false);

    // 3. Successful completion sets undo contract and undoLast projects revert.value optimistically.
    currentCellRevision = 8;
    act(() => {
      void latestAction.change(samplePage.rows[0]!, true);
    });
    await waitFor(() =>
      expect(
        gql.mock.calls.filter(
          ([request]) => request.query === updateDatabaseCellValueMutation,
        ),
      ).toHaveLength(3),
    );
    await act(async () => {
      resolveMutation({ updateDatabaseCellValue: { editRevision: 9 } });
      await Promise.resolve();
    });
    await waitFor(() => expect(latestAction.undo?.revision).toBe(9));
    expect(latestAction.undo?.value).toBe("status.todo");

    act(() => {
      void latestAction.undoLast();
    });
    expect(latestAction.optimisticTarget).toEqual({
      databaseId: "db-1",
      rowId: "row-1",
      selection: "status.todo",
    });
    await waitFor(() =>
      expect(
        gql.mock.calls.filter(
          ([request]) => request.query === updateDatabaseCellValueMutation,
        ),
      ).toHaveLength(4),
    );
    await act(async () => {
      resolveMutation({ updateDatabaseCellValue: { editRevision: 10 } });
      await Promise.resolve();
    });
    await waitFor(() => expect(latestAction.optimisticTarget).toBeNull());
  });

  it("classifies overdue, today, and upcoming due buckets accurately for all-day and timed dates", () => {
    const now = new Date("2026-07-10T12:00:00.000Z");
    expect(
      presentTaskDue(
        {
          start: "2026-07-08T22:00:00.000Z",
          end: null,
          allDay: true,
          timeZone: "Europe/Berlin",
        },
        "en",
        "Europe/Berlin",
        now,
      ),
    ).toMatchObject({ overdue: true, bucket: "overdue" });
    expect(
      presentTaskDue(
        {
          start: "2026-07-09T22:00:00.000Z",
          end: null,
          allDay: true,
          timeZone: "Europe/Berlin",
        },
        "en",
        "Europe/Berlin",
        now,
      ),
    ).toMatchObject({ overdue: false, bucket: "today" });
    expect(
      presentTaskDue(
        {
          start: "2026-07-10T09:00:00.000Z",
          end: null,
          allDay: false,
          timeZone: "Europe/Berlin",
        },
        "en",
        "Europe/Berlin",
        now,
      ),
    ).toMatchObject({ overdue: true, bucket: "overdue" });
    expect(
      presentTaskDue(
        {
          start: "2026-07-10T16:00:00.000Z",
          end: null,
          allDay: false,
          timeZone: "Europe/Berlin",
        },
        "en",
        "Europe/Berlin",
        now,
      ),
    ).toMatchObject({ overdue: false, bucket: "today" });
    expect(
      presentTaskDue(
        {
          start: "2026-07-11T22:00:00.000Z",
          end: null,
          allDay: true,
          timeZone: "Europe/Berlin",
        },
        "en",
        "Europe/Berlin",
        now,
      ),
    ).toMatchObject({ overdue: false, bucket: "upcoming" });
  });

  it("TaskStatusPill triggers 1-click transitions with stopPropagation, optimistic label, busy lock, and read-only static fallback", async () => {
    const change = vi.fn().mockResolvedValue("applied");
    const parentClick = vi.fn();
    const baseRow = samplePage.rows[0]!;
    const makeAction = (
      overrides: Partial<ReturnType<typeof useTaskStatusAction>> = {},
    ) =>
      ({
        canEdit: true,
        pending: null,
        optimisticTarget: null,
        uncertain: null,
        undo: null,
        failed: false,
        refreshFailed: false,
        change,
        recover: vi.fn(),
        undoLast: vi.fn(),
        dismissUndo: vi.fn(),
        ...overrides,
      }) as ReturnType<typeof useTaskStatusAction>;

    const user = userEvent.setup();
    const { rerender } = render(
      <MyoxusUIProvider env="test">
        <div onClick={parentClick}>
          <TaskStatusPill
            row={baseRow}
            statusOptions={samplePage.statusOptions}
            statusAction={makeAction()}
          />
        </div>
      </MyoxusUIProvider>,
    );

    const pill = screen.getByTestId(`task-status-pill-${baseRow.rowId}`);
    expect(pill.tagName).toBe("BUTTON");
    expect(pill.className).toContain("mantine-focus-auto");
    // Managed server color roles (`database.status.*`) must map to non-neutral TagColorRole + swatch.
    expect(pill.getAttribute("data-status-color-role")).toBe("tag.grey");
    expect(
      pill.querySelector('[data-myoxus-ui-role="color-swatch"]'),
    ).not.toBeNull();
    expect(resolveTaskStatusColorRole("database.status.inProgress")).toBe(
      "tag.blue",
    );
    expect(resolveTaskStatusColorRole("database.status.done")).toBe(
      "tag.green",
    );
    expect(resolveTaskPriorityColorRole("database.priority.high")).toBe(
      "tag.orange",
    );
    expect(resolveTaskPriorityColorRole("database.priority.critical")).toBe(
      "tag.red",
    );

    // Keyboard activation (Enter) opens the menu without propagating to parent row.
    pill.focus();
    await user.keyboard("{Enter}");
    expect(parentClick).not.toHaveBeenCalled();

    const doneOption = await screen.findByTestId(
      "task-status-option-status.done",
    );
    expect(
      doneOption.querySelector('[data-myoxus-ui-role="color-swatch"]'),
    ).not.toBeNull();
    await user.click(doneOption);
    expect(change).toHaveBeenCalledWith(
      expect.objectContaining({
        ...baseRow,
        targetStatusGroup: DatabaseStatusGroup.Complete,
      }),
      "status.done",
    );
    expect(parentClick).not.toBeNull();
    expect(parentClick).not.toHaveBeenCalled();

    // Optimistic target updates pill label + paper color immediately and disables trigger while busy.
    rerender(
      <MyoxusUIProvider env="test">
        <div onClick={parentClick}>
          <TaskStatusPill
            row={baseRow}
            statusOptions={samplePage.statusOptions}
            statusAction={makeAction({
              pending: { databaseId: baseRow.databaseId, rowId: baseRow.rowId },
              optimisticTarget: {
                databaseId: baseRow.databaseId,
                rowId: baseRow.rowId,
                selection: "status.done",
              },
            })}
          />
        </div>
      </MyoxusUIProvider>,
    );
    const busyPill = screen.getByTestId(
      `task-status-pill-${baseRow.rowId}`,
    ) as HTMLButtonElement;
    expect(busyPill.textContent).toContain("Completed");
    expect(busyPill.getAttribute("data-status-color-role")).toBe("tag.green");
    expect(busyPill.disabled).toBe(true);
    expect(busyPill.getAttribute("aria-busy")).toBe("true");
    // Clicking while busy must NOT open menu now or pop open later when busy clears.
    fireEvent.click(busyPill);
    expect(
      screen.queryByTestId(`task-status-menu-${baseRow.rowId}`),
    ).toBeNull();
    rerender(
      <MyoxusUIProvider env="test">
        <div onClick={parentClick}>
          <TaskStatusPill
            row={baseRow}
            statusOptions={samplePage.statusOptions}
            statusAction={makeAction()}
          />
        </div>
      </MyoxusUIProvider>,
    );
    expect(
      screen.queryByTestId(`task-status-menu-${baseRow.rowId}`),
    ).toBeNull();

    // Read-only row renders a non-interactive static Badge.
    rerender(
      <MyoxusUIProvider env="test">
        <TaskStatusPill
          row={{ ...baseRow, canEdit: false }}
          statusOptions={samplePage.statusOptions}
          statusAction={makeAction()}
        />
      </MyoxusUIProvider>,
    );
    const readonlyPill = screen.getByTestId(
      `task-status-pill-${baseRow.rowId}`,
    );
    expect(readonlyPill.tagName).not.toBe("BUTTON");
    expect(readonlyPill.getAttribute("data-interactive")).toBe("false");

    // Trashed row renders a static non-interactive Badge.
    rerender(
      <MyoxusUIProvider env="test">
        <TaskStatusPill
          row={{ ...baseRow, deletedAt: "2026-12-20T00:00:00Z" }}
          statusOptions={samplePage.statusOptions}
          statusAction={makeAction()}
        />
      </MyoxusUIProvider>,
    );
    expect(
      screen
        .getByTestId(`task-status-pill-${baseRow.rowId}`)
        .getAttribute("data-interactive"),
    ).toBe("false");

    // Missing status falls back to status-unavailable static Badge.
    rerender(
      <MyoxusUIProvider env="test">
        <TaskStatusPill
          row={{ ...baseRow, status: null }}
          statusOptions={samplePage.statusOptions}
          statusAction={makeAction()}
        />
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByTestId(`task-status-pill-${baseRow.rowId}`).textContent,
    ).toContain("Task status unavailable");
  });

  test("TaskKanban omits empty Archived column under Open lifecycle, keeps empty Done and populated/All Archived, projects boolean & string optimistic moves, and renders semantic due, priority, avatar stack, and column accent roles", () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2026-12-28T12:00:00.000Z"));
      const yesterday = "2026-12-27T00:00:00.000Z";
      const today = "2026-12-28T00:00:00.000Z";
      const upcoming = "2027-01-03T00:00:00.000Z";
      const statusOptions: WorkspaceTaskPage["statusOptions"] = [
        {
          id: "status.todo",
          name: "Todo",
          colorRole: "database.status.todo",
          group: DatabaseStatusGroup.NotStarted,
          position: 0,
        },
        {
          id: "status.in_progress",
          name: "In progress",
          colorRole: "database.status.inProgress",
          group: DatabaseStatusGroup.Active,
          position: 1,
        },
        {
          id: "status.done",
          name: "Done",
          colorRole: "database.status.done",
          group: DatabaseStatusGroup.Complete,
          position: 2,
        },
        {
          id: "status.archived",
          name: "Archived",
          colorRole: "database.status.archived",
          group: DatabaseStatusGroup.Archived,
          position: 3,
        },
      ];
      const overdueRow: WorkspaceTaskPage["rows"][number] = {
        workspaceId: "ws-1",
        databaseId: "db-project",
        rowId: "row-overdue",
        title: "Overdue API Audit",
        projectTitle: "Platform Q4",
        editRevision: 1,
        updatedAt: TIMESTAMP,
        canEdit: true,
        deletedAt: null,
        descriptionPreview: "Verify TLS headers",
        isSubtask: false,
        hasDependencies: false,
        activeDocumentReviewRunId: null,
        documentReviewRole: null,
        hasAssignees: true,
        hasDue: true,
        hasPriority: true,
        blockers: null,
        status: statusOptions[1]!,
        due: { start: yesterday, end: null, allDay: true, timeZone: "UTC" },
        priority: {
          id: "priority.high",
          name: "High",
          colorRole: "database.priority.high",
          position: 3,
        },
        assignees: [
          { id: "u1", name: "Ada Lovelace" },
          { id: "u2", name: "Grace Hopper" },
          { id: "u3", name: "Linus Torvalds" },
          { id: "u4", name: "Alan Turing" },
        ],
      };
      const todayRow: WorkspaceTaskPage["rows"][number] = {
        ...overdueRow,
        rowId: "row-today",
        title: "Due Today Task",
        due: { start: today, end: null, allDay: true, timeZone: "UTC" },
        priority: null,
        assignees: [],
      };
      const upcomingRow: WorkspaceTaskPage["rows"][number] = {
        ...overdueRow,
        rowId: "row-upcoming",
        title: "Upcoming Task",
        due: { start: upcoming, end: null, allDay: true, timeZone: "UTC" },
        priority: null,
        assignees: [],
      };
      const archivedRow: WorkspaceTaskPage["rows"][number] = {
        ...overdueRow,
        rowId: "row-archived",
        title: "Archived Task",
        status: statusOptions[3]!,
        due: { start: yesterday, end: null, allDay: true, timeZone: "UTC" },
        priority: null,
        assignees: [],
      };
      const makeAction = (
        optimisticTarget?: ReturnType<
          typeof useTaskStatusAction
        >["optimisticTarget"],
      ) =>
        ({
          canEdit: true,
          pending: optimisticTarget
            ? {
                databaseId: optimisticTarget.databaseId,
                rowId: optimisticTarget.rowId,
              }
            : null,
          optimisticTarget: optimisticTarget ?? null,
          uncertain: null,
          undo: null,
          failed: false,
          refreshFailed: false,
          change: vi.fn(),
          recover: vi.fn(),
          undoLast: vi.fn(),
          dismissUndo: vi.fn(),
        }) as unknown as ReturnType<typeof useTaskStatusAction>;

      const renderBoard = (
        lifecycle: DatabaseTaskLifecycle,
        rows: WorkspaceTaskPage["rows"],
        options?: {
          display?: {
            project: boolean;
            description: boolean;
            assignees: boolean;
            priority: boolean;
          };
          optimisticTarget?: ReturnType<
            typeof useTaskStatusAction
          >["optimisticTarget"];
        },
      ) => (
        <MyoxusUIProvider env="test">
          <TaskKanban
            page={{
              coverageComplete: true,
              projectCount: 1,
              totalCount: rows.length,
              nextCursor: null,
              statusOptions,
              unavailableProjects: [],
              rows,
            }}
            timeZone="UTC"
            lifecycle={lifecycle}
            defaultDatabaseId="db-default"
            display={
              options?.display ?? {
                project: true,
                description: true,
                assignees: true,
                priority: true,
              }
            }
            onOpenTask={vi.fn()}
            statusAction={makeAction(options?.optimisticTarget)}
            showRowActions={false}
          />
        </MyoxusUIProvider>
      );

      // 1. Open lifecycle with 0 archived cards omits Archived, keeps empty Done visible!
      const { rerender } = render(
        renderBoard(DatabaseTaskLifecycle.Open, [
          overdueRow,
          todayRow,
          upcomingRow,
        ]),
      );
      expect(
        document.querySelector('[data-column-id="status:status.archived"]'),
      ).toBeNull();
      expect(
        document.querySelector('[data-column-id="status:status.done"]'),
      ).not.toBeNull();

      // Card carries semantic column accent stripe (tag.blue -> paletteLineBlue).
      const overdueCard = document.querySelector<HTMLElement>(
        '[data-row-id="row-overdue"]',
      );
      expect(overdueCard?.style.borderInlineStartColor).toContain(
        "--myoxus-palette-line-blue",
      );

      // Semantic due urgency tones: overdue=error, today=info, upcoming=neutral.
      expect(
        screen
          .getByTestId("task-kanban-due-row-overdue")
          .getAttribute("data-due-tone"),
      ).toBe("error");
      expect(
        screen
          .getByTestId("task-kanban-due-row-today")
          .getAttribute("data-due-tone"),
      ).toBe("info");
      expect(
        screen
          .getByTestId("task-kanban-due-row-upcoming")
          .getAttribute("data-due-tone"),
      ).toBe("neutral");

      // Truncated project badge carries title tooltip, priority carries semantic tagColorRole, AvatarStack carries +1 sibling.
      expect(
        screen
          .getByTestId("task-kanban-project-row-overdue")
          .getAttribute("title"),
      ).toBe("Platform Q4");
      expect(
        screen
          .getByTestId("task-kanban-priority-row-overdue")
          .getAttribute("data-priority-color-role"),
      ).toBe("tag.orange");
      expect(
        screen.getByTestId("task-kanban-assignees-row-overdue").textContent,
      ).toContain("+1");

      // 2. Boolean optimistic completion (from card ⋯ Mark complete) moves card into Done and suppresses due urgency!
      rerender(
        renderBoard(DatabaseTaskLifecycle.Open, [overdueRow], {
          optimisticTarget: {
            databaseId: overdueRow.databaseId,
            rowId: overdueRow.rowId,
            selection: true,
          },
        }),
      );
      const doneCol = document.querySelector<HTMLElement>(
        '[data-column-id="status:status.done"]',
      );
      expect(
        doneCol?.querySelector('[data-row-id="row-overdue"]'),
      ).not.toBeNull();
      expect(
        screen
          .getByTestId("task-kanban-due-row-overdue")
          .getAttribute("data-due-tone"),
      ).toBe("neutral");

      // 3. Optimistic string move into status.archived reveals Archived column under Open and suppresses due urgency!
      rerender(
        renderBoard(DatabaseTaskLifecycle.Open, [overdueRow], {
          optimisticTarget: {
            databaseId: overdueRow.databaseId,
            rowId: overdueRow.rowId,
            selection: "status.archived",
          },
        }),
      );
      const archivedCol = document.querySelector<HTMLElement>(
        '[data-column-id="status:status.archived"]',
      );
      expect(
        archivedCol?.querySelector('[data-row-id="row-overdue"]'),
      ).not.toBeNull();
      expect(
        screen
          .getByTestId("task-kanban-due-row-overdue")
          .getAttribute("data-due-tone"),
      ).toBe("neutral");

      // 4. Display toggles hide priority & assignees when disabled, and Archived card suppresses urgency.
      rerender(
        renderBoard(DatabaseTaskLifecycle.Open, [overdueRow, archivedRow], {
          display: {
            project: false,
            description: false,
            assignees: false,
            priority: false,
          },
        }),
      );
      expect(
        screen.queryByTestId("task-kanban-priority-row-overdue"),
      ).toBeNull();
      expect(
        screen.queryByTestId("task-kanban-assignees-row-overdue"),
      ).toBeNull();
      expect(
        screen
          .getByTestId("task-kanban-due-row-archived")
          .getAttribute("data-due-tone"),
      ).toBe("neutral");

      // 5. All lifecycle with 0 archived cards keeps the Archived column visible.
      rerender(renderBoard(DatabaseTaskLifecycle.All, [overdueRow]));
      expect(
        document.querySelector('[data-column-id="status:status.archived"]'),
      ).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  test("guards active formal review tasks against accidental completion in TaskStatusPill and Kanban while allowing non-terminal transitions", async () => {
    const onChanged = vi.fn(async () => undefined);
    const onOpenFormalReview = vi.fn();
    let mutationCalls = 0;

    const reviewRow: WorkspaceTaskPage["rows"][number] = {
      ...samplePage.rows[0]!,
      rowId: "row-review",
      title: "Review: Architecture Spec",
      activeDocumentReviewRunId: "run-review-1",
      documentReviewRole: DocumentReviewTaskRole.REVIEW,
    };

    const gql = vi.fn(
      async ({ query, variables }: { query: unknown; variables?: any }) => {
        if (query === databaseSchemaQuery) {
          return canonicalSchemaResponse("workspace-1", "db-1");
        }
        if (query === databaseRowQuery) {
          return {
            workspace: {
              databaseRow: {
                row: {
                  id: "row-review",
                  databaseId: "db-1",
                  rowKind: "task",
                  title: "Review: Architecture Spec",
                  deletedAt: null,
                  editRevision: 4,
                },
                redacted: false,
                cells: [
                  {
                    fieldId: STATUS_FIELD_ID,
                    editRevision: 4,
                    value: { status: "status.todo" },
                  },
                ],
                cellRevisions: [{ fieldId: STATUS_FIELD_ID, editRevision: 4 }],
              },
            },
          };
        }
        if (query === updateDatabaseCellValueMutation) {
          mutationCalls += 1;
          return {
            updateDatabaseCellValue: {
              rowId: variables.input.rowId,
              fieldId: variables.input.fieldId,
              editRevision: 5,
            },
          };
        }
        throw new Error(`Unexpected query: ${String(query)}`);
      },
    );

    const server = {
      id: "server-1",
      baseUrl: "http://localhost:3010",
      account$: new LiveData({ id: "user-1" }),
      config$: new LiveData({ type: ServerDeploymentType.Standalone }),
      gql,
    };
    const services = new Map<unknown, unknown>([
      [WorkspaceServerService, { server$: new LiveData(server) }],
      [WorkspaceService, { workspace: { id: "workspace-1" } }],
      [GuardService, { can$: () => new LiveData(true) }],
      [GraphQLService, { gql }],
    ]);
    const framework = {
      get: (token: unknown) => {
        if (!services.has(token))
          throw new Error(`Missing service: ${String(token)}`);
        return services.get(token);
      },
      getOptional: (token: unknown) => services.get(token) ?? null,
    } as unknown as FrameworkProvider;

    function Harness() {
      const statusAction = useTaskStatusAction(onChanged, true, {
        onOpenFormalReview,
      });
      return (
        <TaskStatusPill
          row={reviewRow}
          statusOptions={samplePage.statusOptions}
          statusAction={statusAction}
        />
      );
    }

    const user = userEvent.setup();
    render(
      <FrameworkRoot framework={framework}>
        <SWRConfigProvider>
          <MyoxusUIProvider env="test">
            <DatabaseConflictProvider>
              <Harness />
            </DatabaseConflictProvider>
          </MyoxusUIProvider>
        </SWRConfigProvider>
      </FrameworkRoot>,
    );

    // 1. Selecting a Complete status opens the guard modal; choosing "Go to formal decision" blocks the mutation.
    await user.click(screen.getByTestId("task-status-pill-row-review"));
    await user.click(
      await screen.findByTestId("task-status-option-status.done"),
    );
    const formalBtn = await screen.findByTestId("document-review-guard-formal");
    expect(screen.getByTestId("document-review-guard-proceed")).not.toBeNull();
    await user.click(formalBtn);
    await waitFor(() => {
      expect(onOpenFormalReview).toHaveBeenCalledWith({
        databaseId: "db-1",
        rowId: "row-review",
        runId: "run-review-1",
      });
    });
    expect(mutationCalls).toBe(0);

    // 2. Non-terminal transition (In progress) proceeds immediately without triggering the guard modal.
    await user.click(screen.getByTestId("task-status-pill-row-review"));
    await user.click(
      await screen.findByTestId("task-status-option-status.in_progress"),
    );
    await waitFor(() => expect(mutationCalls).toBe(1));
    expect(screen.queryByTestId("document-review-guard-formal")).toBeNull();

    // 3. Choosing "Change anyway (invalidates review)" commits the terminal status mutation.
    await user.click(screen.getByTestId("task-status-pill-row-review"));
    await user.click(
      await screen.findByTestId("task-status-option-status.done"),
    );
    const proceedBtn = await screen.findByTestId(
      "document-review-guard-proceed",
    );
    await user.click(proceedBtn);
    await waitFor(() => expect(mutationCalls).toBe(2));
  });
});
