// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import "../test-editor-boundary";

import {
  createDatabaseRowMutation,
  DatabaseFieldKind,
  DatabaseProfileKind,
  DatabaseStatusGroup,
  DatabaseSystemRole,
  DatabaseTaskScope,
  databaseSchemaQuery,
  databaseTasksQuery,
} from "@myoxus/graphql";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { SWRConfig } from "swr";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { field, record, readyManagedRecord, TIMESTAMP } from "../test-fixtures";
import { TaskQuickAddBar } from "./task-quick-add";
import { TaskKanban } from "./task-kanban";
import { taskDuePresetDateTime } from "./use-task-creation-schema";
import type { useTaskStatusAction } from "./use-task-status-action";

const state = vi.hoisted(() => ({
  gql: vi.fn(),
}));

vi.mock("./use-workspace-tasks", () => ({
  useTaskIdentity: () => ({
    identity: "server/actor/workspace",
    server: { gql: state.gql },
    workspace: { id: "workspace-1" },
    account: { id: "actor-1", label: "Alice", email: "alice@example.com" },
    availability: { status: "available" },
  }),
}));
vi.mock("@myoxus/core/components/hooks/myoxus/use-user-preferences", () => ({
  useRegionalPreferences: () => ({ timezone: "Europe/Berlin" }),
}));
vi.mock("@myoxus/core/components/member-selector", () => ({
  MemberSelector: ({ onChange }: { onChange: (ids: string[]) => void }) => (
    <button type="button" onClick={() => onChange(["member-2"])}>
      Pick member
    </button>
  ),
}));
vi.mock("@myoxus/i18n", async () =>
  (await import("../test-i18n-mock")).createDatabaseTestI18nModule(),
);

const statusField = field(
  "status-field",
  DatabaseFieldKind.Status,
  "Status",
  1,
);
statusField.config.status = {
  defaultOptionId: "status.todo",
  options: [
    {
      id: "status.todo",
      name: "Todo",
      colorRole: "tag.blue",
      group: DatabaseStatusGroup.NotStarted,
      position: 0,
    },
    {
      id: "status.in_progress",
      name: "In progress",
      colorRole: "tag.yellow",
      group: DatabaseStatusGroup.Active,
      position: 1,
    },
    {
      id: "status.archived",
      name: "Archived",
      colorRole: "tag.gray",
      group: DatabaseStatusGroup.Archived,
      position: 2,
    },
  ],
};
const assigneesField = field(
  "assignees-field",
  DatabaseFieldKind.Users,
  "Assignees",
  2,
);
const dueField = field("due-field", DatabaseFieldKind.DateTime, "Due", 3);
dueField.config.dateTime = {
  defaultTimeZone: "Europe/Berlin",
  allowReminders: true,
};
const priorityField = field(
  "priority-field",
  DatabaseFieldKind.Select,
  "Priority",
  4,
);
priorityField.config.select = {
  options: [
    { id: "priority.high", name: "High", colorRole: "tag.red", position: 0 },
  ],
};

const managedSchema = readyManagedRecord({
  ...record,
  database: {
    ...record.database,
    profileKind: DatabaseProfileKind.Project,
    systemRole: DatabaseSystemRole.WorkspaceTasks,
  },
  fields: [
    ...record.fields,
    statusField,
    assigneesField,
    dueField,
    priorityField,
  ],
  fieldRoles: (
    [
      ["task.status", statusField.id],
      ["task.assignees", assigneesField.id],
      ["task.dueDate", dueField.id],
      ["task.priority", priorityField.id],
    ] as const
  ).map(([roleKey, fieldId]) => ({
    databaseId: record.database.id,
    profileKind: DatabaseProfileKind.Project,
    roleKey,
    fieldId,
    rowKindScope: "task",
    required: false,
    config: {},
    createdAt: TIMESTAMP,
    updatedAt: TIMESTAMP,
  })),
});

const destination = {
  id: managedSchema.database.id,
  databaseId: managedSchema.database.id,
  title: "Workspace Tasks",
  workspaceTasks: true,
  editRevision: 1,
  managedSchema: managedSchema.managedSchema!,
};

beforeEach(() => {
  state.gql.mockReset();
});
afterEach(cleanup);

test("taskDuePresetDateTime computes timezone-exact all-day instants across today, tomorrow, and next-week", () => {
  const fixedNow = new Date("2026-07-10T10:00:00.000Z");
  expect(taskDuePresetDateTime("today", "Europe/Berlin", fixedNow)).toEqual({
    start: "2026-07-09T22:00:00.000Z",
    end: null,
    allDay: true,
    timeZone: "Europe/Berlin",
  });
  expect(taskDuePresetDateTime("tomorrow", "Europe/Berlin", fixedNow)).toEqual({
    start: "2026-07-10T22:00:00.000Z",
    end: null,
    allDay: true,
    timeZone: "Europe/Berlin",
  });
  expect(taskDuePresetDateTime("next-week", "Europe/Berlin", fixedNow)).toEqual(
    {
      start: "2026-07-16T22:00:00.000Z",
      end: null,
      allDay: true,
      timeZone: "Europe/Berlin",
    },
  );
});

test("TaskQuickAddBar supports title-only fast submit before schema settles, consecutive Enter capture, custom date popover, metadata cells, and non-replayable uncertain recovery", async () => {
  let resolveSchema!: (value: unknown) => void;
  let schemaResolved = false;
  let createdCount = 0;
  state.gql.mockImplementation(async ({ query }) => {
    if (query === databaseSchemaQuery) {
      if (schemaResolved) return { workspace: { database: managedSchema } };
      return new Promise((resolve) => {
        resolveSchema = (value) => {
          schemaResolved = true;
          resolve(value);
        };
      });
    }
    if (query === createDatabaseRowMutation) {
      createdCount += 1;
      if (createdCount === 3) {
        throw new Error("ambiguous network timeout");
      }
      return { createDatabaseRow: { row: { id: `row-${createdCount}` } } };
    }
    if (query === databaseTasksQuery) {
      return {
        workspace: {
          databaseTasks: {
            totalCount: 0,
            rows: [],
          },
        },
      };
    }
    throw new Error("Unexpected query");
  });

  const onCreated = vi.fn();
  const user = userEvent.setup();
  render(
    <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
      <MyoxusUIProvider env="test">
        <TaskQuickAddBar
          scope={DatabaseTaskScope.Mine}
          projects={[destination]}
          defaultDestination={destination}
          onCreated={onCreated}
          onOpenTask={vi.fn()}
          onOpenProject={vi.fn()}
        />
      </MyoxusUIProvider>
    </SWRConfig>,
  );

  const input = screen.getByTestId("task-quick-add-input") as HTMLInputElement;
  await user.click(input);

  // Title-only Enter submits immediately with cells: [] even before schema resolves.
  await user.type(input, "Fast pre-schema task{Enter}");
  await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1));
  const firstCreate = state.gql.mock.calls.find(
    ([req]) => req.query === createDatabaseRowMutation,
  );
  expect(firstCreate?.[0].variables.input.cells).toEqual([]);
  expect(input.value).toBe("");
  await waitFor(() => expect(document.activeElement).toBe(input));

  // Resolve schema and verify metadata pills + Choose date… popover stay mounted without blur collapse.
  resolveSchema({ workspace: { database: managedSchema } });
  await waitFor(() =>
    expect(
      (screen.getByTestId("task-quick-add-due") as HTMLButtonElement).disabled,
    ).toBe(false),
  );

  await user.click(screen.getByTestId("task-quick-add-due"));
  await user.click(await screen.findByTestId("task-quick-add-due-custom"));
  // Custom date popover must actually open (not get immediately closed by MenuItem default closeMenuOnClick).
  expect(
    await screen.findByRole("textbox", { name: "Due date" }),
  ).not.toBeNull();
  await user.keyboard("{Escape}");
  expect(screen.getByTestId("task-quick-add-meta")).not.toBeNull();

  // Pick Today + High priority + submit second task.
  await user.click(screen.getByTestId("task-quick-add-due"));
  await user.click(await screen.findByTestId("task-quick-add-due-today"));
  await user.click(screen.getByTestId("task-quick-add-priority"));
  await user.click(
    await screen.findByTestId("task-quick-add-priority-priority.high"),
  );
  await user.type(input, "Second task with metadata{Enter}");
  await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(2));
  const createCalls = state.gql.mock.calls.filter(
    ([req]) => req.query === createDatabaseRowMutation,
  );
  expect(createCalls[1][0].variables.input.cells).toEqual(
    expect.arrayContaining([
      { fieldId: assigneesField.id, value: { users: ["actor-1"] } },
      { fieldId: priorityField.id, value: { select: "priority.high" } },
      expect.objectContaining({
        fieldId: dueField.id,
        value: {
          dateTime: expect.objectContaining({
            allDay: true,
            timeZone: "Europe/Berlin",
          }),
        },
      }),
    ]),
  );

  // Third entry fails ambiguously -> locks into uncertain recovery without automatic replay.
  await user.type(input, "Ambiguous task{Enter}");
  await screen.findByTestId("task-quick-add-uncertain");
  expect(input.disabled).toBe(true);
  await user.click(screen.getByTestId("task-quick-add-check"));
  await screen.findByTestId("task-quick-add-allow-retry");
  await user.click(screen.getByTestId("task-quick-add-allow-retry"));
  expect(input.disabled).toBe(false);
});

test("TaskQuickAddBar avoids false warning flash while destinations are loading", () => {
  render(
    <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
      <MyoxusUIProvider env="test">
        <TaskQuickAddBar
          scope={DatabaseTaskScope.Mine}
          projects={[]}
          defaultDestination={undefined}
          destinationsLoading
          onCreated={vi.fn()}
          onOpenTask={vi.fn()}
          onOpenProject={vi.fn()}
        />
      </MyoxusUIProvider>
    </SWRConfig>,
  );
  expect(screen.queryByTestId("task-quick-add-unavailable")).toBeNull();
  expect(
    (screen.getByTestId("task-quick-add-input") as HTMLInputElement).disabled,
  ).toBe(true);
});

test("TaskKanban enables inline column quick-add strictly on non-archived columns, submits column status, and protects uncertain recovery", async () => {
  let createAttempts = 0;
  state.gql.mockImplementation(async ({ query }) => {
    if (query === databaseSchemaQuery) {
      return { workspace: { database: managedSchema } };
    }
    if (query === createDatabaseRowMutation) {
      createAttempts += 1;
      if (createAttempts === 2) {
        throw new Error("ambiguous kanban failure");
      }
      return { createDatabaseRow: { row: { id: "kanban-row-1" } } };
    }
    if (query === databaseTasksQuery) {
      return { workspace: { databaseTasks: { totalCount: 0, rows: [] } } };
    }
    throw new Error("Unexpected query");
  });

  const onCreated = vi.fn();
  const user = userEvent.setup();
  const statusAction = {
    canEdit: true,
    pending: false,
    uncertain: false,
    failed: false,
    refreshFailed: false,
    undo: null,
    optimisticTarget: null,
    change: vi.fn(),
    undoLast: vi.fn(),
    recover: vi.fn(),
  } as unknown as ReturnType<typeof useTaskStatusAction>;

  render(
    <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
      <MyoxusUIProvider env="test">
        <TaskKanban
          page={{
            totalCount: 0,
            projectCount: 1,
            coverageComplete: true,
            unavailableProjects: [],
            statusOptions: statusField.config.status!.options,
            rows: [],
            nextCursor: null,
          }}
          timeZone="Europe/Berlin"
          defaultDatabaseId={destination.id}
          display={{
            project: true,
            description: true,
            assignees: false,
            priority: false,
          }}
          onOpenTask={vi.fn()}
          statusAction={statusAction}
          quickAdd={{
            server: { gql: state.gql } as never,
            identity: "server/actor/workspace",
            workspaceId: "workspace-1",
            actorId: "actor-1",
            scope: DatabaseTaskScope.Mine,
            projects: [destination],
            defaultDestination: destination,
            onCreated,
            onOpenCreatedTask: vi.fn(),
            onOpenProject: vi.fn(),
          }}
        />
      </MyoxusUIProvider>
    </SWRConfig>,
  );

  // Strictly 2 Add task buttons (Todo & In progress); Archived omits its add button completely.
  const addButtons = await screen.findAllByRole("button", {
    name: /Add task/i,
  });
  expect(addButtons).toHaveLength(2);
  expect(screen.queryByRole("button", { name: /Archived/i })).toBeNull();

  await user.click(addButtons[1]);
  const columnInput = await screen.findByTestId(
    "kanban-quick-add-input-status.in_progress",
  );
  await user.type(columnInput, "Ship column card{Enter}");
  await waitFor(() => expect(onCreated).toHaveBeenCalledOnce());
  const createCall = state.gql.mock.calls.find(
    ([req]) => req.query === createDatabaseRowMutation,
  );
  expect(createCall?.[0].variables.input.cells).toEqual([
    { fieldId: statusField.id, value: { status: "status.in_progress" } },
    { fieldId: assigneesField.id, value: { users: ["actor-1"] } },
  ]);

  // Second attempt fails ambiguously -> Cancel is disabled until uncertain review completes.
  await user.type(columnInput, "Ambiguous kanban card{Enter}");
  await screen.findByTestId("kanban-quick-add-uncertain");
  expect(
    (
      screen.getByTestId(
        "kanban-quick-add-cancel-status.in_progress",
      ) as HTMLButtonElement
    ).disabled,
  ).toBe(true);
  await user.click(screen.getByTestId("kanban-quick-add-check"));
  await user.click(await screen.findByTestId("kanban-quick-add-allow-retry"));
  expect(
    (
      screen.getByTestId(
        "kanban-quick-add-cancel-status.in_progress",
      ) as HTMLButtonElement
    ).disabled,
  ).toBe(false);
});
