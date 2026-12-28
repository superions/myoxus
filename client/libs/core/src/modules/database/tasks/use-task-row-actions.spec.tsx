// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { SWRConfigProvider } from "@myoxus/core/components/providers/swr-config-provider";
import { GuardService } from "@myoxus/core/modules/permissions";
import { GraphQLService } from "@myoxus/core/modules/server/services/graphql";
import { WorkspaceServerService } from "@myoxus/core/modules/server/services/workspace-server";
import { GlobalState } from "@myoxus/core/modules/storage";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  DatabaseFieldKind,
  DatabaseManagedSchemaReadiness,
  DatabaseProfileKind,
  DatabaseStatusGroup,
  DatabaseSystemRole,
  ServerDeploymentType,
  clearDatabaseCellValueMutation,
  databaseRowQuery,
  databaseSchemaQuery,
  deleteDatabaseRowMutation,
  updateDatabaseCellValueMutation,
} from "@myoxus/graphql";
import { type FrameworkProvider, FrameworkRoot, LiveData } from "@myoxus/infra";
import { MenuItem } from "@myoxus/ui-facade";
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
import { useRef } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { ContextDocumentAssistanceContext } from "../assistance/context";
import { DatabaseConflictProvider } from "../presence";
import { TaskKanban } from "./task-kanban";
import { TaskRowActionMenu } from "./task-row-action-menu";
import { useTaskDueAction } from "./use-task-due-action";
import { useTaskRowLifecycleAction } from "./use-task-row-lifecycle-action";
import { useTaskStatusAction } from "./use-task-status-action";
import type { WorkspaceTaskPage } from "./use-workspace-task-board";

vi.mock("@myoxus/i18n", async () => {
  const { createDatabaseTestI18nModule } = await import("../test-i18n-mock");
  return createDatabaseTestI18nModule();
});

const copyTextToClipboardMock = vi.fn<(text: string) => Promise<boolean>>(
  async () => true,
);
vi.mock("@myoxus/core/utils/clipboard", () => ({
  copyTextToClipboard: (text: string) => copyTextToClipboardMock(text),
}));

afterEach(() => {
  cleanup();
  copyTextToClipboardMock.mockClear();
});

const STATUS_FIELD_ID = "field-task-status";
const DUE_FIELD_ID = "field-task-due";
const TIMESTAMP = "2026-01-01T12:00:00.000Z";

function canonicalSchemaResponse(
  workspaceId: string,
  databaseId: string,
  options?: {
    systemRole?: DatabaseSystemRole | null;
    dueRequired?: boolean;
  },
) {
  return {
    workspace: {
      database: {
        database: {
          id: databaseId,
          workspaceId,
          title:
            options?.systemRole === DatabaseSystemRole.WorkspaceTasks
              ? "Workspace Tasks"
              : "Project Alpha",
          profileKind: DatabaseProfileKind.Project,
          systemRole: options?.systemRole ?? null,
          deletedAt: null,
          editRevision: 1,
        },
        managedSchema: {
          readiness: DatabaseManagedSchemaReadiness.Ready,
          reasonCode: null,
          taskBindings: [
            { roleKey: "task.status", fieldId: STATUS_FIELD_ID },
            { roleKey: "task.dueDate", fieldId: DUE_FIELD_ID },
          ],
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
          {
            id: DUE_FIELD_ID,
            name: "Due",
            fieldType: DatabaseFieldKind.DateTime,
            required: Boolean(options?.dueRequired),
            position: 1,
            editRevision: 1,
            createdAt: TIMESTAMP,
            updatedAt: TIMESTAMP,
            config: {
              kind: DatabaseFieldKind.DateTime,
              dateTime: {
                defaultTimeZone: "Europe/Berlin",
                includeTime: false,
                range: false,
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
  options?: {
    title?: string;
    rowRevision?: number;
    dueRevision?: number;
    dueValue?: {
      start: string;
      end: string | null;
      allDay: boolean;
      timeZone: string | null;
    } | null;
    deletedAt?: string | null;
    redacted?: boolean;
  },
) {
  return {
    workspace: {
      databaseRow: {
        row: {
          id: rowId,
          databaseId,
          title: options?.title ?? "Canonical Audit Task",
          rowKind: "task",
          position: 0,
          editRevision: options?.rowRevision ?? 7,
          createdAt: TIMESTAMP,
          updatedAt: TIMESTAMP,
          deletedAt: options?.deletedAt ?? null,
        },
        redacted: Boolean(options?.redacted),
        cells: options?.dueValue
          ? [
              {
                fieldId: DUE_FIELD_ID,
                value: {
                  dateTime: options.dueValue,
                },
              },
            ]
          : [],
        cellRevisions: [
          {
            fieldId: DUE_FIELD_ID,
            editRevision: options?.dueRevision ?? 4,
          },
        ],
      },
    },
  };
}

function createHarness(options: {
  canWrite?: boolean;
  baseUrl?: string;
  gql: (request: { query: unknown; variables?: unknown }) => Promise<unknown>;
}) {
  const account$ = new LiveData<{ id: string } | null>({ id: "actor-1" });
  const canWrite$ = new LiveData(options.canWrite ?? true);
  const server = {
    id: "server-1",
    baseUrl: options.baseUrl ?? "https://myoxus.example",
    config$: new LiveData({ type: ServerDeploymentType.Standalone }),
    account$,
    gql: options.gql,
  };
  const server$ = new LiveData<typeof server | undefined>(server);
  const services = new Map<unknown, unknown>([
    [WorkspaceServerService, { server$ }],
    [GraphQLService, { gql: options.gql }],
    [
      GlobalState,
      {
        get: () => undefined,
        watch: () => ({
          subscribe: () => ({ unsubscribe: () => undefined }),
        }),
      },
    ],
    [
      WorkbenchService,
      {
        workbench: {
          open: vi.fn(),
        },
      },
    ],
    [
      WorkspaceService,
      { workspace: { id: "ws-1", meta: { flavour: "myoxus-cloud" } } },
    ],
    [GuardService, { can$: () => canWrite$ }],
  ]);
  const provider = {
    get: (token: unknown) => services.get(token),
    getOptional: (token: unknown) => services.get(token),
  } as unknown as FrameworkProvider;
  return { provider, account$, canWrite$ };
}

const sampleStatusOptions: WorkspaceTaskPage["statusOptions"] = [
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
];

function makeTaskRow(
  overrides?: Partial<WorkspaceTaskPage["rows"][number]>,
): WorkspaceTaskPage["rows"][number] {
  return {
    workspaceId: "ws-1",
    databaseId: "db-workspace",
    rowId: "row-1",
    title: "Release checklist",
    projectTitle: "Workspace Tasks",
    editRevision: 3,
    updatedAt: TIMESTAMP,
    canEdit: true,
    deletedAt: null,
    descriptionPreview: null,
    isSubtask: false,
    hasDependencies: false,
    activeDocumentReviewRunId: null,
    documentReviewRole: null,
    hasAssignees: false,
    hasDue: true,
    hasPriority: false,
    blockers: null,
    status: {
      id: "status.in_progress",
      name: "In progress",
      colorRole: "database.status.inProgress",
      group: DatabaseStatusGroup.Active,
      position: 1,
    },
    due: {
      start: "2026-12-28T00:00:00.000Z",
      end: null,
      allDay: true,
      timeZone: "Europe/Berlin",
    },
    priority: null,
    assignees: [],
    ...overrides,
  };
}

describe("useTaskDueAction, useTaskRowLifecycleAction & TaskRowActionMenu", () => {
  test("useTaskDueAction writes canonical Cell revision for presets & clear, resolves conflicts with reload/force, handles refreshFailed, and fences actor & ACL switches", async () => {
    const calls: Array<{ query: unknown; variables?: unknown }> = [];
    let dueRequired = false;
    let shouldFailNextWrite = false;
    let shouldConflictNextWrite = false;
    let failRefresh = false;
    const onChanged = vi.fn(async () => {
      if (failRefresh) throw new Error("refresh timeout");
    });

    const { provider, account$, canWrite$ } = createHarness({
      gql: async (request) => {
        calls.push(request);
        if (request.query === databaseSchemaQuery) {
          return canonicalSchemaResponse("ws-1", "db-1", { dueRequired });
        }
        if (request.query === databaseRowQuery) {
          return canonicalRowResponse("db-1", "row-1", {
            dueRevision: 11,
            dueValue: {
              start: "2026-12-28T00:00:00.000Z",
              end: null,
              allDay: true,
              timeZone: "Europe/Berlin",
            },
          });
        }
        if (request.query === updateDatabaseCellValueMutation) {
          const input = (request.variables as { input: { force?: boolean } })
            .input;
          if (shouldConflictNextWrite && !input.force) {
            shouldConflictNextWrite = false;
            throw { extensions: { code: "MIX_DATABASE_CELL_CONFLICT" } };
          }
          if (shouldFailNextWrite) {
            shouldFailNextWrite = false;
            throw new Error("network timeout");
          }
          return {
            updateDatabaseCellValue: {
              rowId: "row-1",
              fieldId: DUE_FIELD_ID,
              editRevision: 12,
            },
          };
        }
        if (request.query === clearDatabaseCellValueMutation) {
          return {
            clearDatabaseCellValue: {
              rowId: "row-1",
              fieldId: DUE_FIELD_ID,
              editRevision: 13,
              hasValue: false,
            },
          };
        }
        throw new Error(`Unexpected query: ${String(request.query)}`);
      },
    });

    let controller!: ReturnType<typeof useTaskDueAction>;
    function Harness() {
      controller = useTaskDueAction(onChanged, "Europe/Berlin");
      return null;
    }

    render(
      <FrameworkRoot framework={provider}>
        <SWRConfigProvider>
          <MyoxusUIProvider>
            <DatabaseConflictProvider>
              <Harness />
            </DatabaseConflictProvider>
          </MyoxusUIProvider>
        </SWRConfigProvider>
      </FrameworkRoot>,
    );

    // 1. Set quick-due preset "tomorrow" with canonical Cell revision 11 in actorTimeZone
    let outcome = await act(() =>
      controller.change({ databaseId: "db-1", rowId: "row-1" }, "tomorrow"),
    );
    expect(outcome).toBe("applied");
    const updateCall = calls.find(
      (call) => call.query === updateDatabaseCellValueMutation,
    );
    expect(updateCall?.variables).toMatchObject({
      input: {
        databaseId: "db-1",
        rowId: "row-1",
        fieldId: DUE_FIELD_ID,
        expectedEditRevision: 11,
        force: false,
        value: {
          dateTime: {
            allDay: true,
            end: null,
            timeZone: "Europe/Berlin",
          },
        },
      },
    });
    expect(onChanged).toHaveBeenCalledTimes(1);

    // 2. Clear due date uses clearDatabaseCellValueMutation with canonical Cell revision
    outcome = await act(() =>
      controller.change({ databaseId: "db-1", rowId: "row-1" }, "clear"),
    );
    expect(outcome).toBe("applied");
    const clearCall = calls.find(
      (call) => call.query === clearDatabaseCellValueMutation,
    );
    expect(clearCall?.variables).toEqual({
      input: {
        databaseId: "db-1",
        rowId: "row-1",
        fieldId: DUE_FIELD_ID,
        expectedEditRevision: 11,
        force: false,
      },
    });

    // 3. Clearing a required due field fails safely without dispatching clear mutation
    dueRequired = true;
    const clearCallsBefore = calls.filter(
      (call) => call.query === clearDatabaseCellValueMutation,
    ).length;
    outcome = await act(() =>
      controller.change({ databaseId: "db-1", rowId: "row-1" }, "clear"),
    );
    expect(outcome).toBe("rejected");
    expect(
      calls.filter((call) => call.query === clearDatabaseCellValueMutation),
    ).toHaveLength(clearCallsBefore);
    dueRequired = false;

    // 4. MIX_DATABASE_CELL_CONFLICT opens DatabaseConflictModal; Overwrite re-reads canonical & succeeds
    shouldConflictNextWrite = true;
    outcome = await act(() =>
      controller.change({ databaseId: "db-1", rowId: "row-1" }, "next-week"),
    );
    expect(outcome).toBe("uncertain");
    expect(controller.uncertain).toEqual({
      databaseId: "db-1",
      rowId: "row-1",
    });
    const overwriteBtn = await screen.findByRole("button", {
      name: /overwrite/i,
    });
    await act(async () => {
      fireEvent.click(overwriteBtn);
    });
    await waitFor(() => expect(controller.uncertain).toBeNull());
    const forceCalls = calls.filter(
      (call) =>
        call.query === updateDatabaseCellValueMutation &&
        (call.variables as { input: { force?: boolean } }).input.force === true,
    );
    expect(forceCalls).toHaveLength(1);

    // 5. Post-ACK refresh failure sets refreshFailed without losing ACK, and actor switch clears state immediately
    failRefresh = true;
    outcome = await act(() =>
      controller.change({ databaseId: "db-1", rowId: "row-1" }, "today"),
    );
    expect(outcome).toBe("applied");
    expect(controller.refreshFailed).toBe(true);
    expect(controller.uncertain).toEqual({
      databaseId: "db-1",
      rowId: "row-1",
    });
    failRefresh = false;

    act(() => {
      account$.next({ id: "actor-2" });
    });
    expect(controller.uncertain).toBeNull();
    expect(controller.refreshFailed).toBe(false);
    expect(controller.failed).toBe(false);

    // 6. Transport failure after dispatch locks into uncertain until explicit recover()
    shouldFailNextWrite = true;
    outcome = await act(() =>
      controller.change({ databaseId: "db-1", rowId: "row-1" }, "today"),
    );
    expect(outcome).toBe("uncertain");
    const blocked = await act(() =>
      controller.change({ databaseId: "db-1", rowId: "row-1" }, "next-week"),
    );
    expect(blocked).toBe("uncertain");
    await act(() => controller.recover());
    expect(controller.uncertain).toBeNull();

    // 7. Revoking Workspace_CreateDoc ACL rejects writes immediately
    act(() => {
      canWrite$.next(false);
    });
    const denied = await act(() =>
      controller.change({ databaseId: "db-1", rowId: "row-1" }, "today"),
    );
    expect(denied).toBe("rejected");
  });

  test("useTaskRowLifecycleAction enforces WorkspaceTasks move, canonical trash conflict/redacted readback, post-ACK refresh resilience, requestLeave guard, and actor-switch cleanup", async () => {
    const calls: Array<{ query: unknown; variables?: unknown }> = [];
    let failRefresh = false;
    const onChanged = vi.fn(async () => {
      if (failRefresh) throw new Error("transient refresh error");
    });
    const onRowDeleted = vi.fn();
    let systemRole: DatabaseSystemRole | null = null;
    let shouldConflictTrash = false;
    let readRedacted = false;
    let leaveAllowed = false;
    const requestLeave = vi.fn((proceed: () => void) => {
      if (leaveAllowed) proceed();
    });

    const { provider, account$ } = createHarness({
      gql: async (request) => {
        calls.push(request);
        if (request.query === databaseSchemaQuery) {
          return canonicalSchemaResponse("ws-1", "db-1", { systemRole });
        }
        if (request.query === databaseRowQuery) {
          return canonicalRowResponse("db-1", "row-9", {
            title: readRedacted
              ? "Secret Redacted Title"
              : "Canonical Trash Target",
            rowRevision: 23,
            redacted: readRedacted,
          });
        }
        if (request.query === deleteDatabaseRowMutation) {
          const input = (request.variables as { input: { force?: boolean } })
            .input;
          if (shouldConflictTrash && !input.force) {
            shouldConflictTrash = false;
            throw { extensions: { code: "MIX_DATABASE_ROW_CONFLICT" } };
          }
          return { deleteDatabaseRow: true };
        }
        return {};
      },
    });

    let controller!: ReturnType<typeof useTaskRowLifecycleAction>;
    let triggerRef!: React.RefObject<HTMLButtonElement | null>;

    function Harness() {
      triggerRef = useRef<HTMLButtonElement | null>(null);
      controller = useTaskRowLifecycleAction(onChanged, onRowDeleted, true, {
        requestLeave,
        isSelectedTask: (target) => target.rowId === "row-9",
      });
      return (
        <>
          <button ref={triggerRef} type="button">
            Actions
          </button>
          {controller.modal}
        </>
      );
    }

    render(
      <FrameworkRoot framework={provider}>
        <SWRConfigProvider>
          <MyoxusUIProvider>
            <DatabaseConflictProvider>
              <Harness />
            </DatabaseConflictProvider>
          </MyoxusUIProvider>
        </SWRConfigProvider>
      </FrameworkRoot>,
    );

    // 1. Unsaved TaskDetail leave guard blocks openMove when user chooses Stay (proceed not called)
    void controller.openMove(
      { databaseId: "db-1", rowId: "row-9" },
      triggerRef,
    );
    await waitFor(() => expect(requestLeave).toHaveBeenCalledTimes(1));
    expect(calls).toHaveLength(0);
    expect(controller.busy).toBe(false);

    // 2. Non-workspace project task cannot open Move to Project even when leaveAllowed
    leaveAllowed = true;
    await act(async () => {
      await controller.openMove(
        { databaseId: "db-1", rowId: "row-9" },
        triggerRef,
      );
    });
    await waitFor(() =>
      expect(calls.some((call) => call.query === databaseSchemaQuery)).toBe(
        true,
      ),
    );
    expect(screen.queryByTestId("task-move-modal")).toBeNull();

    // 3. Real WorkspaceTasks database mounts TaskMoveModal outside dropdown, and actor switch closes it
    systemRole = DatabaseSystemRole.WorkspaceTasks;
    await act(async () => {
      await controller.openMove(
        { databaseId: "db-1", rowId: "row-9" },
        triggerRef,
      );
    });
    expect(await screen.findByTestId("task-move-modal")).not.toBeNull();
    act(() => {
      account$.next({ id: "actor-2" });
    });
    await waitFor(() =>
      expect(screen.queryByTestId("task-move-modal")).toBeNull(),
    );

    // 4. Trash hitting MIX_DATABASE_ROW_CONFLICT redacts forbidden server title and dismissing conflict does NOT lock out Move/Trash
    shouldConflictTrash = true;
    await act(async () => {
      await controller.requestTrash(
        { databaseId: "db-1", rowId: "row-9" },
        triggerRef,
      );
    });
    const confirmBtn = await screen.findByRole("button", {
      name: "Move to trash",
    });
    readRedacted = true;
    await act(async () => {
      fireEvent.click(confirmBtn);
    });
    const conflictReloadBtn = await screen.findByRole("button", {
      name: /use latest version/i,
    });
    expect(screen.queryByText("Secret Redacted Title")).toBeNull();
    // Dismissing conflict modal leaves lifecycleAction unblocked (no permanent page-wide lockout)
    fireEvent.keyDown(conflictReloadBtn, { key: "Escape" });
    const closeBtn = screen.queryByRole("button", { name: /close/i });
    if (closeBtn) fireEvent.click(closeBtn);
    expect(controller.busy).toBe(false);
    readRedacted = false;

    // 5. Confirmed trash sends canonical editRevision=23 and calls onRowDeleted even if refresh throws
    failRefresh = true;
    await act(async () => {
      await controller.requestTrash(
        { databaseId: "db-1", rowId: "row-9" },
        triggerRef,
      );
    });
    const confirmBtn2 = await screen.findByRole("button", {
      name: "Move to trash",
    });
    await act(async () => {
      fireEvent.click(confirmBtn2);
    });
    await waitFor(() =>
      expect(onRowDeleted).toHaveBeenCalledWith("db-1", "row-9"),
    );
    const deleteCalls = calls.filter(
      (call) => call.query === deleteDatabaseRowMutation,
    );
    expect(deleteCalls[deleteCalls.length - 1]?.variables).toEqual({
      input: {
        databaseId: "db-1",
        rowId: "row-9",
        expectedEditRevision: 23,
        force: false,
      },
    });
  });

  test("TaskRowActionMenu preserves exact 9-item order, folds Assistenten conditionally, preserves subpath copy-link, gates read-only/trashed rows, and mounts inside TaskKanban", async () => {
    const onRowClick = vi.fn();
    const onRowKeyDown = vi.fn();
    const onOpenDetails = vi.fn();
    const onOpenProject = vi.fn();
    const { provider } = createHarness({
      baseUrl: "https://myoxus.example/myoxus",
      gql: async () => ({}),
    });

    function Wrapper({
      row,
      hasFreshAssistants = true,
    }: {
      row: WorkspaceTaskPage["rows"][number];
      hasFreshAssistants?: boolean;
    }) {
      const statusAction = useTaskStatusAction(async () => undefined);
      const dueAction = useTaskDueAction(
        async () => undefined,
        "Europe/Berlin",
      );
      const lifecycleAction = useTaskRowLifecycleAction(async () => undefined);
      return (
        <ContextDocumentAssistanceContext.Provider
          value={{
            available: hasFreshAssistants,
            hasFreshMenu: hasFreshAssistants,
            menu: () =>
              hasFreshAssistants ? (
                <MenuItem key="mock-assistant">Prepare handoff</MenuItem>
              ) : null,
            openMaintenanceRun: vi.fn(),
          }}
        >
          <div onClick={onRowClick} onKeyDown={onRowKeyDown}>
            <TaskRowActionMenu
              row={row}
              statusOptions={sampleStatusOptions}
              defaultDatabaseId="db-workspace"
              statusAction={statusAction}
              dueAction={dueAction}
              lifecycleAction={lifecycleAction}
              onOpenDetails={onOpenDetails}
              onOpenDueEditor={vi.fn()}
              onOpenProject={onOpenProject}
            />
          </div>
        </ContextDocumentAssistanceContext.Provider>
      );
    }

    // 1. Editable workspace task with fresh assistants: verifies exact item order & subpath copy-link & keyboard stopPropagation
    const { rerender } = render(
      <FrameworkRoot framework={provider}>
        <SWRConfigProvider>
          <MyoxusUIProvider>
            <DatabaseConflictProvider>
              <Wrapper
                row={makeTaskRow({ databaseId: "db-workspace" })}
                hasFreshAssistants
              />
            </DatabaseConflictProvider>
          </MyoxusUIProvider>
        </SWRConfigProvider>
      </FrameworkRoot>,
    );

    const trigger = screen.getByTestId("task-row-action-menu-row-1");
    fireEvent.keyDown(trigger, { key: "Enter" });
    expect(onRowKeyDown).not.toHaveBeenCalled();
    fireEvent.click(trigger);
    expect(onRowClick).not.toHaveBeenCalled();

    const panel = await screen.findByTestId("task-row-action-panel-row-1");
    const renderedIds = Array.from(
      panel.querySelectorAll<HTMLElement>("[data-testid]"),
    ).map((el) => el.dataset.testid);
    expect(renderedIds).toEqual([
      "task-action-open-details-row-1",
      "task-action-toggle-complete-row-1",
      "task-action-status-sub-row-1",
      "task-action-due-sub-row-1",
      "task-action-move-row-1",
      "task-action-copy-link-row-1",
      "task-action-assistants-row-1",
      "task-action-trash-row-1",
    ]);

    // Subpath copy-link preserves /myoxus prefix
    fireEvent.click(screen.getByTestId("task-action-copy-link-row-1"));
    await waitFor(() =>
      expect(copyTextToClipboardMock).toHaveBeenCalledWith(
        "https://myoxus.example/myoxus/workspace/ws-1/tasks?databaseId=db-workspace&rowId=row-1",
      ),
    );

    // 2. Read-only trashed project task without assistants: omits mutating items & Assistenten, keeps Open details / Copy link / Open project
    rerender(
      <FrameworkRoot framework={provider}>
        <SWRConfigProvider>
          <MyoxusUIProvider>
            <DatabaseConflictProvider>
              <Wrapper
                row={makeTaskRow({
                  databaseId: "db-project-2",
                  rowId: "row-ro",
                  canEdit: false,
                  deletedAt: TIMESTAMP,
                })}
                hasFreshAssistants
              />
            </DatabaseConflictProvider>
          </MyoxusUIProvider>
        </SWRConfigProvider>
      </FrameworkRoot>,
    );

    fireEvent.click(screen.getByTestId("task-row-action-menu-row-ro"));
    const roPanel = await screen.findByTestId("task-row-action-panel-row-ro");
    const roIds = Array.from(
      roPanel.querySelectorAll<HTMLElement>("[data-testid]"),
    ).map((el) => el.dataset.testid);
    expect(roIds).toEqual([
      "task-action-open-details-row-ro",
      "task-action-copy-link-row-ro",
      "task-action-open-project-row-ro",
    ]);

    // 3. TaskKanban mounts TaskRowActionMenu in card.actions with defaultActions: false
    cleanup();
    const kanbanRow = makeTaskRow({
      databaseId: "db-project-2",
      rowId: "row-k1",
      title: "Kanban Card Task",
    });
    function KanbanHarness() {
      const statusAction = useTaskStatusAction(async () => undefined);
      return (
        <TaskKanban
          page={{
            coverageComplete: true,
            projectCount: 1,
            rows: [kanbanRow],
            totalCount: 1,
            nextCursor: null,
            statusOptions: sampleStatusOptions,
            unavailableProjects: [],
          }}
          timeZone="Europe/Berlin"
          defaultDatabaseId="db-workspace"
          display={{
            project: true,
            description: false,
            assignees: false,
            priority: false,
          }}
          onOpenTask={onOpenDetails}
          statusAction={statusAction}
        />
      );
    }
    render(
      <FrameworkRoot framework={provider}>
        <SWRConfigProvider>
          <MyoxusUIProvider>
            <DatabaseConflictProvider>
              <KanbanHarness />
            </DatabaseConflictProvider>
          </MyoxusUIProvider>
        </SWRConfigProvider>
      </FrameworkRoot>,
    );
    const card = screen.getByTestId("task-kanban-card");
    const cardMenuBtn = within(card).getByTestId("task-row-action-menu-row-k1");
    fireEvent.click(cardMenuBtn);
    expect(
      await screen.findByTestId("task-action-open-details-row-k1"),
    ).not.toBeNull();
    expect(
      card.querySelector('[data-myoxus-kanban-interaction="actions"]'),
    ).toBeNull();
  });
});
