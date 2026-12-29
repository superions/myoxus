// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */
import "../test-editor-boundary";

import { GlobalState } from "@myoxus/core/modules/storage";
import { GraphQLError } from "@myoxus/error";
import {
  AssistantContext,
  AssistantNativeActionKind,
  AssistantValueType,
  DatabaseManagedSchemaReadiness,
  DocumentReviewDecisionKind,
  DocumentReviewLifecycleState,
  WorkspaceAutomationRunOrigin,
  WorkspaceAutomationRunStatus,
  decideDocumentReviewMutation,
  documentMetadataQuery,
  documentReviewForTaskQuery,
  documentReviewPreflightQuery,
  documentReviewRequestQuery,
  prepareDocumentReviewQuery,
  startDocumentReviewMutation,
  stopDocumentReviewMutation,
  type DocumentReviewFragmentFragment,
  type DocumentReviewPreflightFragmentFragment,
  type PreparedDocumentReviewFragmentFragment,
} from "@myoxus/graphql";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { SWRConfig } from "swr";
import {
  afterAll,
  afterEach,
  beforeAll,
  beforeEach,
  expect,
  test,
  vi,
} from "vitest";
import { assistantPackagesFixture } from "../presentation/test-fixtures";
import { assistantValue } from "../presentation/values";
import { DocumentReviewDecisionView } from "./document-review";
import { DocumentReviewRequestModal } from "./document-review-request-modal";

const fixture = vi.hoisted(() => ({
  gql: vi.fn(),
  storage: new Map<string, unknown>(),
}));

vi.mock("@myoxus/i18n", async () =>
  (await import("../test-i18n-mock")).createDatabaseTestI18nModule(),
);
vi.mock("@myoxus/core/components/hooks/myoxus/use-user-preferences", () => ({
  useRegionalPreferences: () => ({
    locale: "en",
    timezone: "Europe/Berlin",
    dateFormat: "year-month-day",
    timeFormat: "24-hour",
  }),
}));
vi.mock("@myoxus/core/components/member-selector", () => ({
  InlineMemberList: ({ members }: { members: string[] }) => (
    <span>{members.join(",")}</span>
  ),
  MemberSelectorInline: ({ selected }: { selected: string[] }) => (
    <span>{selected.join(",")}</span>
  ),
}));
vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  const { Observable, Subject } = await import("rxjs");
  const changes = new Subject<string>();
  const storageOwner = {
    getConfirmed: async (key: string) => fixture.storage.get(key),
    watch: (key: string) =>
      new Observable((subscriber) => {
        subscriber.next(fixture.storage.get(key));
        return changes.subscribe((changed) => {
          if (changed === key) subscriber.next(fixture.storage.get(key));
        });
      }),
    setConfirmed: async (key: string, value: unknown) => {
      if (value !== undefined) fixture.storage.set(key, value);
      else fixture.storage.delete(key);
      changes.next(key);
    },
  };
  const serviceMap = (service: { name?: string }) => {
    if (service === GlobalState) return storageOwner;
    if (service.name === "GraphQLService") return { gql: fixture.gql };
    if (service.name === "WorkbenchService")
      return { workbench: { openDoc: vi.fn(), open: vi.fn() } };
    return undefined;
  };
  return {
    ...actual,
    useService: (service: { name?: string }) => {
      const resolved = serviceMap(service);
      if (!resolved) throw new Error(`Unexpected service ${service.name}`);
      return resolved;
    },
    useServiceOptional: serviceMap,
  };
});
vi.mock("../tasks/use-workspace-tasks", async () => {
  const { LiveData, useLiveData } = await import("@myoxus/infra");
  const account$ = new LiveData<{ id: string } | null>({ id: "user-alpha" });
  const server = {
    id: "server-1",
    baseUrl: "http://myoxus.local",
    account$,
    gql: fixture.gql,
  };
  return {
    useTaskIdentity: () => {
      const account = useLiveData(account$);
      return {
        server,
        account,
        workspace: { id: "ws-1" },
        availability: { status: "available" },
        identity: account ? `server-1/${account.id}/ws-1` : null,
      };
    },
    useTaskDestinations: () => ({
      defaultDestination: {
        databaseId: "db-tasks",
        title: "Workspace Tasks",
        managedSchema: { readiness: DatabaseManagedSchemaReadiness.Ready },
      },
      readyDestinations: [
        {
          id: "db-tasks",
          databaseId: "db-tasks",
          title: "Workspace Tasks",
          workspaceTasks: true,
          managedSchema: { readiness: DatabaseManagedSchemaReadiness.Ready },
        },
      ],
      destinationError: null,
    }),
  };
});

const fonts = Object.getOwnPropertyDescriptor(document, "fonts");
beforeAll(() =>
  Object.defineProperty(document, "fonts", {
    configurable: true,
    value: { addEventListener: vi.fn(), removeEventListener: vi.fn() },
  }),
);
afterAll(() => {
  if (fonts) Object.defineProperty(document, "fonts", fonts);
  else Reflect.deleteProperty(document, "fonts");
});
afterEach(cleanup);
beforeEach(() => {
  fixture.storage.clear();
  fixture.gql.mockReset();
});

const reviewDescriptor = assistantPackagesFixture(
  AssistantContext.TaskContainerAssistance,
).find((pkg) =>
  pkg.components.some(
    (c) => c.action.kind === AssistantNativeActionKind.RequestDocumentReview,
  ),
)!;

function makePreflight(): DocumentReviewPreflightFragmentFragment {
  return {
    documentTitle: "Doc",
    reviewerCanRead: true,
    reviewerCanDecide: true,
    missingRequiredMetadataCount: 0,
    unresolvedCommentCount: 0,
    activeReviewRunId: null,
    activeStatusSchemaKey: "review",
    supportsAutoStatusTransition: true,
    canCreateNamedVersion: true,
    suggestedReviewerId: "user-beta",
    suggestedDeadlineAt: null,
  };
}

function makePreparedPlan(): PreparedDocumentReviewFragmentFragment {
  const deadlineAt = new Date(Date.now() + 7 * 86_400_000).toISOString();
  return {
    target: { databaseId: "db-tasks", taskId: null },
    package: reviewDescriptor.identity,
    answers: [
      {
        input: "document",
        value: assistantValue(AssistantValueType.Document, {
          documentId: "uuid-doc-1",
        }),
      },
      {
        input: "reviewer",
        value: assistantValue(AssistantValueType.Members, {
          memberIds: ["user-beta"],
        }),
      },
      {
        input: "title",
        value: assistantValue(AssistantValueType.Text, { text: "Review: Doc" }),
      },
      {
        input: "deadline",
        value: assistantValue(AssistantValueType.DateTime, {
          dateTime: {
            start: deadlineAt,
            end: null,
            allDay: false,
            timeZone: "Europe/Berlin",
          },
        }),
      },
    ],
    locale: "en",
    clientVersion: 1,
    executionAvailable: true,
    planDigest: "digest-uuid-doc-1",
    sourceDocumentId: "uuid-doc-1",
    sourceExternalId: "ext-doc-1",
    sourceRevision: "rev-1",
    reviewerId: "user-beta",
    destinationDatabaseId: "db-tasks",
    title: "Review: Doc",
    deadlineAt,
    deadlineTimeZone: "Europe/Berlin",
    sourceMetadataDeadline: null,
    note: null,
    createHandoverTask: false,
    autoTransitionStatus: true,
    autoVersionOnApproval: true,
    previousReviewRunId: null,
  };
}

function makeReceipt(
  requestId: string,
  overrides: Partial<DocumentReviewFragmentFragment> = {},
): DocumentReviewFragmentFragment {
  const plan = makePreparedPlan();
  return {
    run: {
      id: `run-${requestId}`,
      workspaceId: "ws-1",
      origin: WorkspaceAutomationRunOrigin.DocumentReview,
      status: WorkspaceAutomationRunStatus.Running,
      requestId,
      queuedAt: new Date().toISOString(),
      startedAt: new Date().toISOString(),
      finishedAt: null,
      errorMessage: null,
      attemptCount: 1,
    } as DocumentReviewFragmentFragment["run"],
    acceptedPlan: plan,
    acceptedDescriptor: reviewDescriptor,
    waitId: "wait-1",
    expectedTaskEditRevision: 1,
    expectedStatusEditRevision: 1,
    sourceAvailable: true,
    currentSourceRevision: "rev-1",
    reviewTaskId: "task-1",
    followUpTaskId: "task-2",
    reviewTaskAvailable: true,
    followUpTaskAvailable: false,
    decision: null,
    reason: null,
    canApprove: false,
    canRequestChanges: false,
    canRetry: false,
    canStop: true,
    reasonCode: null,
    documentTitle: "Doc",
    requesterId: "user-alpha",
    reviewerId: "user-beta",
    note: null,
    approvalNote: null,
    reviewState: DocumentReviewLifecycleState.Pending,
    reviewSnapshotId: "snap-1",
    approvedVersionId: null,
    approvedVersionHistoryId: null,
    approvedVersionLabel: null,
    autoTransitionStatus: true,
    autoVersionOnApproval: true,
    createHandoverTask: false,
    automationOutcomes: null,
    sourceChangedSinceStart: false,
    previousReviewRunId: null,
    createdAt: new Date().toISOString(),
    decidedAt: null,
    ...overrides,
  };
}

test("maps MIX_REVIEW_* errors, clears deterministic failures, and recovers uncertain start via requestId across Back -> Continue without duplicate runs", async () => {
  const user = userEvent.setup();
  let preparePhase = 0;
  let startCalls = 0;
  let readbackCalls = 0;

  fixture.gql.mockImplementation(async ({ query, variables }) => {
    if (query === documentMetadataQuery) {
      return {
        documentMetadata: {
          docId: "uuid-doc-1",
          workspaceId: "ws-1",
          fields: [],
        },
      };
    }
    if (query === documentReviewPreflightQuery) {
      expect(variables.docId).toBe("ext-doc-1");
      return {
        currentUser: { id: "user-alpha" },
        workspace: { id: "ws-1", documentReviewPreflight: makePreflight() },
      };
    }
    if (query === prepareDocumentReviewQuery) {
      preparePhase += 1;
      if (preparePhase === 1) {
        throw new GraphQLError("no access", {
          extensions: { code: "MIX_REVIEW_REVIEWER_NO_DOC_ACCESS" },
        });
      }
      return {
        currentUser: { id: "user-alpha" },
        workspace: { id: "ws-1", prepareDocumentReview: makePreparedPlan() },
      };
    }
    if (query === startDocumentReviewMutation) {
      startCalls += 1;
      if (startCalls === 1) {
        throw new GraphQLError("non-retryable", {
          extensions: { code: "MIX_AUTOMATION_RUN_NOT_RETRYABLE" },
        });
      }
      throw new Error("network timeout after server accepted");
    }
    if (query === documentReviewRequestQuery) {
      readbackCalls += 1;
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          documentReviewRequest: makeReceipt(variables.requestId),
        },
      };
    }
    throw new Error(`Unexpected query ${query.id}`);
  });

  const onCreated = vi.fn();
  render(
    <MyoxusUIProvider env="test">
      <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
        <DocumentReviewRequestModal
          open
          onOpenChange={vi.fn()}
          descriptor={reviewDescriptor}
          initialDocument={{
            id: "uuid-doc-1",
            externalId: "ext-doc-1",
            title: "Doc",
          }}
          lockDocument
          onCreated={onCreated}
        />
      </SWRConfig>
    </MyoxusUIProvider>,
  );

  await screen.findByTestId("document-review-preflight-ok");

  await user.click(screen.getByTestId("document-review-next"));
  expect(
    within(
      await screen.findByTestId("document-review-prepare-error"),
    ).getByText(/does not have read access/i),
  ).toBeTruthy();

  await user.click(screen.getByTestId("document-review-next"));
  await screen.findByTestId("document-review-step-confirm");

  // Deterministic error clears GlobalState; uncertain network error preserves requestId.
  await user.click(screen.getByTestId("document-review-submit"));
  await screen.findByTestId("document-review-start-error");
  expect(fixture.storage.size).toBe(0);

  await user.click(screen.getByTestId("document-review-submit"));
  await screen.findByTestId("document-review-start-error");
  expect(fixture.storage.size).toBe(1);

  // Back -> Continue with unchanged planDigest recovers via readback without a duplicate start.
  await user.click(screen.getByTestId("document-review-back"));
  await screen.findByTestId("document-review-step-configure");
  await user.click(screen.getByTestId("document-review-next"));
  await screen.findByTestId("document-review-step-confirm");
  await user.click(screen.getByTestId("document-review-submit"));

  await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1));
  expect(readbackCalls).toBe(1);
  expect(startCalls).toBe(2);
  expect(fixture.storage.size).toBe(0);
});

test("DocumentReviewDecisionView guards empty reason and Stop confirmation, forwards approval note, and suppresses invalidation banner on ChangesRequested follow-up", async () => {
  const user = userEvent.setup();
  const pending = makeReceipt("req-1", {
    reviewTaskId: "task-review",
    canApprove: true,
    canRequestChanges: true,
    canStop: true,
  });
  const approved = makeReceipt("req-1", {
    reviewTaskId: "task-review",
    reviewState: DocumentReviewLifecycleState.Approved,
    decision: DocumentReviewDecisionKind.Approve,
    approvalNote: "Ready to publish.",
    canStop: false,
  });
  const revision = makeReceipt("req-changes", {
    reviewTaskId: "task-review-orig",
    followUpTaskId: "task-revision",
    followUpTaskAvailable: true,
    reviewState: DocumentReviewLifecycleState.ChangesRequested,
    decision: DocumentReviewDecisionKind.RequestChanges,
    reason: "Clarify rollback steps.",
    reasonCode: "DOCUMENT_REVIEW_SOURCE_CHANGED",
    sourceChangedSinceStart: true,
    canStop: false,
  });

  let activeRow = "task-review";
  let current = pending;
  const captured: { input: Record<string, unknown> | null } = { input: null };
  let stopCalls = 0;

  fixture.gql.mockImplementation(async ({ query, variables }) => {
    if (query === documentReviewForTaskQuery) {
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          documentReviewForTask:
            activeRow === "task-review" ? current : revision,
        },
      };
    }
    if (query === decideDocumentReviewMutation) {
      captured.input = variables.input;
      current = approved;
      return { decideDocumentReview: approved };
    }
    if (query === stopDocumentReviewMutation) {
      stopCalls += 1;
      return { stopDocumentReview: current };
    }
    throw new Error(`Unexpected query ${query.id}`);
  });

  const { rerender } = render(
    <MyoxusUIProvider env="test">
      <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
        <DocumentReviewDecisionView
          databaseId="db-tasks"
          rowId="task-review"
          revision="rev-1"
          onChanged={vi.fn(async () => undefined)}
        />
      </SWRConfig>
    </MyoxusUIProvider>,
  );

  await screen.findByTestId("document-review-task-card");

  // Empty reason cannot submit RequestChanges.
  await user.click(
    screen.getByTestId("document-review-request-changes-toggle"),
  );
  await user.click(
    screen.getByTestId("document-review-request-changes-submit"),
  );
  expect(captured.input).toBeNull();
  await user.click(screen.getByRole("button", { name: "Cancel" }));

  // Stop requires modal confirmation.
  await user.click(screen.getByTestId("document-review-actions-trigger"));
  await user.click(await screen.findByTestId("document-review-stop-action"));
  expect(stopCalls).toBe(0);
  await user.click(await screen.findByTestId("confirm-modal-cancel"));
  expect(stopCalls).toBe(0);

  // Approve forwards optional note with reason=null.
  await user.click(screen.getByTestId("document-review-add-approval-note"));
  await user.type(
    await screen.findByTestId("document-review-approval-note-input"),
    "Ready to publish.",
  );
  await user.click(screen.getByTestId("document-review-approve-submit"));
  await waitFor(() => expect(captured.input).not.toBeNull());
  expect(captured.input?.decision).toBe(DocumentReviewDecisionKind.Approve);
  expect(captured.input?.note).toBe("Ready to publish.");
  expect(captured.input?.reason).toBeNull();

  // Author edits on a ChangesRequested follow-up task must NOT trigger an invalidation warning.
  activeRow = "task-revision";
  rerender(
    <MyoxusUIProvider env="test">
      <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
        <DocumentReviewDecisionView
          databaseId="db-tasks"
          rowId="task-revision"
          revision="rev-2"
          onChanged={vi.fn(async () => undefined)}
        />
      </SWRConfig>
    </MyoxusUIProvider>,
  );
  const callout = await screen.findByTestId("document-review-revision-callout");
  expect(callout.textContent).toContain("Clarify rollback steps.");
  expect(screen.queryByTestId("document-review-reason-notice")).toBeNull();
});
