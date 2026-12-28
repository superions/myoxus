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
import { afterEach, describe, expect, test, vi } from "vitest";

import { DatabaseConflictProvider } from "../presence";
import { TaskKanban } from "./task-kanban";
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
      expect(column).toBeTruthy();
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
});
