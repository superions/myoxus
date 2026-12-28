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
  DocumentReviewStatusTransitionOutcome,
  WorkspaceAutomationRunOrigin,
  WorkspaceAutomationRunStatus,
  databaseTaskDestinationsQuery,
  decideDocumentReviewMutation,
  documentMetadataQuery,
  documentReviewForTaskQuery,
  documentReviewPreflightQuery,
  documentReviewQuery,
  documentReviewRequestQuery,
  indexerSearchDocsQuery,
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
import { useState } from "react";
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
import {
  DocumentReviewDecisionView,
  documentReviewReasonCopy,
} from "./document-review";
import { DocumentReviewRequestModal } from "./document-review-request-modal";

const fixture = vi.hoisted(() => ({
  gql: vi.fn(),
  persist: vi.fn(),
  read: vi.fn(),
  openDoc: vi.fn(),
  open: vi.fn(),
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
    <span data-testid="inline-member-list">{members.join(",")}</span>
  ),
  MemberSelectorInline: ({
    selected,
    readonly,
    onChange,
  }: {
    selected: string[];
    readonly?: boolean;
    onChange: (ids: string[]) => void;
  }) => (
    <div data-testid={readonly ? "member-readonly" : "member-picker"}>
      <span
        data-testid={readonly ? "member-readonly-value" : "member-picker-value"}
      >
        {selected.join(",")}
      </span>
      {!readonly ? (
        <>
          <button
            type="button"
            data-testid="pick-no-access"
            onClick={() => onChange(["user-no-access"])}
          >
            Pick no access
          </button>
          <button
            type="button"
            data-testid="pick-beta"
            onClick={() => onChange(["user-beta"])}
          >
            Pick beta
          </button>
        </>
      ) : null}
    </div>
  ),
}));
vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  const { Observable, Subject } = await import("rxjs");
  const storageChanges = new Subject<string>();
  const storageOwner = {
    getConfirmed: (key: string) => fixture.read(key),
    watch: (key: string) =>
      new Observable((subscriber) => {
        subscriber.next(fixture.storage.get(key));
        return storageChanges.subscribe((changed) => {
          if (changed === key) subscriber.next(fixture.storage.get(key));
        });
      }),
    setConfirmed: async (key: string, value: unknown) => {
      await fixture.persist(key, value);
      if (value !== undefined) fixture.storage.set(key, value);
      else fixture.storage.delete(key);
      storageChanges.next(key);
    },
  };
  const serviceMap = (service: { name?: string }) => {
    if (service === GlobalState) return storageOwner;
    if (service.name === "GraphQLService") return { gql: fixture.gql };
    if (service.name === "WorkbenchService")
      return { workbench: { openDoc: fixture.openDoc, open: fixture.open } };
    if (service.name === "OrganizeService") return undefined;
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

const reviewDescriptor = assistantPackagesFixture(
  AssistantContext.TaskContainerAssistance,
).find((pkg) =>
  pkg.components.some(
    (c) => c.action.kind === AssistantNativeActionKind.RequestDocumentReview,
  ),
)!;

function makePreflight(
  overrides: Partial<DocumentReviewPreflightFragmentFragment> = {},
): DocumentReviewPreflightFragmentFragment {
  return {
    documentTitle: "Quarterly Architecture Security Review Specification",
    reviewerCanRead: true,
    reviewerCanDecide: true,
    missingRequiredMetadataCount: 0,
    unresolvedCommentCount: 0,
    activeReviewRunId: null,
    activeStatusSchemaKey: "review",
    supportsAutoStatusTransition: true,
    canCreateNamedVersion: true,
    suggestedReviewerId: null,
    suggestedDeadlineAt: null,
    ...overrides,
  };
}

function makePreparedPlan(
  docId: string,
  title: string,
  reviewerId: string,
): PreparedDocumentReviewFragmentFragment {
  const deadlineAt = new Date(Date.now() + 7 * 86_400_000).toISOString();
  return {
    target: { databaseId: "db-tasks", taskId: null },
    package: reviewDescriptor.identity,
    answers: [
      {
        input: "document",
        value: assistantValue(AssistantValueType.Document, {
          documentId: docId,
        }),
      },
      {
        input: "reviewer",
        value: assistantValue(AssistantValueType.Members, {
          memberIds: [reviewerId],
        }),
      },
      {
        input: "title",
        value: assistantValue(AssistantValueType.Text, { text: title }),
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
      {
        input: "autoTransitionStatus",
        value: assistantValue(AssistantValueType.Boolean, { boolean: true }),
      },
      {
        input: "autoVersionOnApproval",
        value: assistantValue(AssistantValueType.Boolean, { boolean: true }),
      },
      {
        input: "createHandoverTask",
        value: assistantValue(AssistantValueType.Boolean, { boolean: false }),
      },
    ],
    locale: "en",
    clientVersion: 1,
    executionAvailable: true,
    planDigest: `digest-${docId}`,
    sourceDocumentId: docId,
    sourceExternalId: `ext-${docId}`,
    sourceRevision: "rev-1",
    reviewerId,
    destinationDatabaseId: "db-tasks",
    title,
    deadlineAt,
    deadlineTimeZone: "Europe/Berlin",
    sourceMetadataDeadline: null,
    note: "Please verify section 3",
    createHandoverTask: false,
    autoTransitionStatus: true,
    autoVersionOnApproval: true,
    previousReviewRunId: null,
  };
}

function makeReviewReceipt(
  plan: PreparedDocumentReviewFragmentFragment,
  requestId: string,
): DocumentReviewFragmentFragment {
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
    documentTitle: "Quarterly Architecture Security Review Specification",
    requesterId: "user-alpha",
    reviewerId: plan.reviewerId,
    note: plan.note,
    approvalNote: null,
    reviewState: DocumentReviewLifecycleState.Pending,
    reviewSnapshotId: "snap-1",
    approvedVersionId: null,
    approvedVersionHistoryId: null,
    approvedVersionLabel: null,
    autoTransitionStatus: plan.autoTransitionStatus,
    autoVersionOnApproval: plan.autoVersionOnApproval,
    createHandoverTask: plan.createHandoverTask,
    automationOutcomes: null,
    sourceChangedSinceStart: false,
    previousReviewRunId: null,
    createdAt: new Date().toISOString(),
    decidedAt: null,
  };
}

beforeEach(() => {
  fixture.storage.clear();
  fixture.gql.mockReset();
  fixture.persist.mockReset().mockResolvedValue(undefined);
  fixture.read
    .mockReset()
    .mockImplementation(async (key: string) => fixture.storage.get(key));
  fixture.openDoc.mockReset();
  fixture.open.mockReset();
});

test("shows pre-flight no-access warning, transitions to green on valid reviewer, prepares summary, and clears per-requestId transport so subsequent reviews are never locked", async () => {
  const user = userEvent.setup();
  const createdIds: string[] = [];
  let startCount = 0;

  fixture.gql.mockImplementation(async ({ query, variables }) => {
    if (query === documentMetadataQuery) {
      return {
        documentMetadata: {
          docId: variables.docId === "ext-doc-2" ? "uuid-doc-2" : "uuid-doc-1",
          workspaceId: "ws-1",
          fields: [{ key: "status", reference: { label: "Draft" } }],
        },
      };
    }
    if (query === documentReviewPreflightQuery) {
      const reviewerId = variables.reviewerId;
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          documentReviewPreflight: makePreflight({
            documentTitle:
              variables.docId === "uuid-doc-2" ||
              variables.docId === "ext-doc-2"
                ? "Second Policy Document"
                : "Quarterly Architecture Security Review Specification",
            reviewerCanRead:
              reviewerId === "user-no-access"
                ? false
                : reviewerId
                  ? true
                  : null,
            reviewerCanDecide: reviewerId ? true : null,
            missingRequiredMetadataCount: 2,
          }),
        },
      };
    }
    if (query === prepareDocumentReviewQuery) {
      const answers = variables.input.answers as Record<
        string,
        { value: unknown }
      >;
      const docId = String(answers.document.value);
      const reviewerId = (answers.reviewer.value as string[])[0];
      const title = String(answers.title.value);
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          prepareDocumentReview: makePreparedPlan(docId, title, reviewerId),
        },
      };
    }
    if (query === startDocumentReviewMutation) {
      startCount += 1;
      const input = variables.input;
      const docId = String(input.answers.document.value);
      const reviewerId = (input.answers.reviewer.value as string[])[0];
      const title = String(input.answers.title.value);
      return {
        startDocumentReview: makeReviewReceipt(
          makePreparedPlan(docId, title, reviewerId),
          input.requestId,
        ),
      };
    }
    if (query === databaseTaskDestinationsQuery) {
      return { workspace: { databaseTaskDestinations: { projects: [] } } };
    }
    throw new Error(`Unexpected query ${query.id}`);
  });

  function Harness() {
    const [open, setOpen] = useState(true);
    const [doc, setDoc] = useState({
      externalId: "ext-doc-1",
      title: "Initial",
    });
    return (
      <MyoxusUIProvider env="test">
        <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
          <button
            type="button"
            data-testid="reopen-second"
            onClick={() => {
              setDoc({
                externalId: "ext-doc-2",
                title: "Second Policy Document",
              });
              setOpen(true);
            }}
          >
            Reopen second
          </button>
          <DocumentReviewRequestModal
            open={open}
            onOpenChange={setOpen}
            descriptor={reviewDescriptor}
            initialDocument={doc}
            lockDocument
            onCreated={(review) => createdIds.push(review.run.requestId ?? "")}
          />
        </SWRConfig>
      </MyoxusUIProvider>
    );
  }

  render(<Harness />);

  await screen.findByText(
    "Quarterly Architecture Security Review Specification",
  );
  await waitFor(() =>
    expect(
      (screen.getByTestId("document-review-title-input") as HTMLInputElement)
        .value,
    ).toBe("Review: Quarterly Architecture Security Review Specification"),
  );
  expect(
    screen.getByTestId("document-review-selected-doc-status"),
  ).toBeTruthy();
  expect(screen.getByTestId("document-review-preflight-hints")).toBeTruthy();

  await user.click(screen.getByTestId("pick-no-access"));
  await screen.findByTestId("document-review-preflight-no-read");
  expect(screen.getByTestId("document-review-preflight-open-doc")).toBeTruthy();

  await user.click(screen.getByTestId("pick-beta"));
  await screen.findByTestId("document-review-preflight-ok");
  expect(screen.queryByTestId("document-review-preflight-no-read")).toBeNull();

  await user.click(screen.getByTestId("document-review-next"));
  await screen.findByTestId("document-review-step-confirm");
  expect(screen.getByTestId("document-review-outcome-approve")).toBeTruthy();
  expect(screen.getByTestId("document-review-outcome-changes")).toBeTruthy();
  expect(screen.getByTestId("document-review-access-note")).toBeTruthy();

  await user.click(screen.getByTestId("document-review-submit"));
  await waitFor(() => expect(startCount).toBe(1));
  expect(createdIds).toHaveLength(1);
  expect(fixture.storage.size).toBe(0);

  await user.click(screen.getByTestId("reopen-second"));
  await screen.findByText("Second Policy Document");
  await user.click(screen.getByTestId("pick-beta"));
  await screen.findByTestId("document-review-preflight-ok");
  await user.click(screen.getByTestId("document-review-next"));
  await screen.findByTestId("document-review-step-confirm");
  await user.click(screen.getByTestId("document-review-submit"));
  await waitFor(() => expect(startCount).toBe(2));
  expect(createdIds).toHaveLength(2);
  expect(createdIds[0]).not.toBe(createdIds[1]);
  expect(fixture.storage.size).toBe(0);
});

test("maps MIX_REVIEW_* and deterministic MIX_AUTOMATION_* errors, and preserves pending requestId across Back -> Continue after uncertain start", async () => {
  const user = userEvent.setup();
  let preparePhase = 0;
  let startPhase = 0;
  let startCalls = 0;
  let readbackCalls = 0;
  let capturedRequestId = "";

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
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          documentReviewPreflight: makePreflight({
            suggestedReviewerId: "user-beta",
          }),
        },
      };
    }
    if (query === prepareDocumentReviewQuery) {
      preparePhase += 1;
      if (preparePhase === 1) {
        throw new GraphQLError("reviewer lacks doc access", {
          extensions: { code: "MIX_REVIEW_REVIEWER_NO_DOC_ACCESS" },
        });
      }
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          prepareDocumentReview: makePreparedPlan(
            "uuid-doc-1",
            "Review: Doc",
            "user-beta",
          ),
        },
      };
    }
    if (query === startDocumentReviewMutation) {
      startCalls += 1;
      startPhase += 1;
      if (startPhase === 1) {
        throw new GraphQLError("destination note too long", {
          extensions: { code: "MIX_AUTOMATION_RUN_NOT_RETRYABLE" },
        });
      }
      capturedRequestId = variables.input.requestId;
      if (startPhase === 2) {
        throw new Error("network timeout after server accepted");
      }
      return {
        startDocumentReview: makeReviewReceipt(
          makePreparedPlan("uuid-doc-1", "Review: Doc", "user-beta"),
          variables.input.requestId,
        ),
      };
    }
    if (query === documentReviewRequestQuery) {
      readbackCalls += 1;
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          documentReviewRequest: makeReviewReceipt(
            makePreparedPlan("uuid-doc-1", "Review: Doc", "user-beta"),
            variables.requestId,
          ),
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

  // First prepare rejects with MIX_REVIEW_REVIEWER_NO_DOC_ACCESS -> localized message.
  await user.click(screen.getByTestId("document-review-next"));
  const errorNotice = await screen.findByTestId(
    "document-review-prepare-error",
  );
  expect(
    within(errorNotice).getByText(/does not have read access/i),
  ).toBeTruthy();

  // Retry prepare succeeds -> Step 2.
  await user.click(screen.getByTestId("document-review-next"));
  await screen.findByTestId("document-review-step-confirm");

  // Deterministic MIX_AUTOMATION_RUN_NOT_RETRYABLE clears GlobalState cleanly.
  await user.click(screen.getByTestId("document-review-submit"));
  await screen.findByTestId("document-review-start-error");
  expect(fixture.storage.size).toBe(0);

  // Uncertain network error retains requestId in GlobalState.
  await user.click(screen.getByTestId("document-review-submit"));
  await screen.findByTestId("document-review-start-error");
  expect(startCalls).toBe(2);
  expect(fixture.storage.size).toBe(1);

  // Back -> Continue with unchanged planDigest MUST preserve requestId & uncertain recovery!
  await user.click(screen.getByTestId("document-review-back"));
  await screen.findByTestId("document-review-step-configure");
  await user.click(screen.getByTestId("document-review-next"));
  await screen.findByTestId("document-review-step-confirm");

  await user.click(screen.getByTestId("document-review-submit"));
  await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1));
  expect(readbackCalls).toBe(1);
  expect(startCalls).toBe(2);
  expect(capturedRequestId).toBeTruthy();
  expect(fixture.storage.size).toBe(0);
});

test("switching documents via picker clears stale pre-flight and adopts the new document's smart defaults", async () => {
  const user = userEvent.setup();
  const futureMetadataDeadline = new Date(
    Date.now() + 20 * 86_400_000,
  ).toISOString();

  fixture.gql.mockImplementation(async ({ query, variables }) => {
    if (query === indexerSearchDocsQuery) {
      return {
        workspace: {
          searchDocs: [
            {
              docId: "uuid-doc-a",
              externalId: "ext-doc-a",
              title: "Doc Alpha",
            },
            { docId: "uuid-doc-b", externalId: "ext-doc-b", title: "Doc Beta" },
          ],
        },
      };
    }
    if (query === documentMetadataQuery) {
      return {
        documentMetadata: {
          docId: variables.docId,
          workspaceId: "ws-1",
          fields: [],
        },
      };
    }
    if (query === documentReviewPreflightQuery) {
      if (variables.docId === "uuid-doc-a") {
        return {
          currentUser: { id: "user-alpha" },
          workspace: {
            id: "ws-1",
            documentReviewPreflight: makePreflight({
              documentTitle: "Doc Alpha",
              suggestedReviewerId: "user-bob",
              suggestedDeadlineAt: futureMetadataDeadline,
              activeReviewRunId: "run-alpha",
            }),
          },
        };
      }
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          documentReviewPreflight: makePreflight({
            documentTitle: "Doc Beta",
            suggestedReviewerId: "user-carol",
            suggestedDeadlineAt: null,
            activeReviewRunId: null,
          }),
        },
      };
    }
    throw new Error(`Unexpected query ${query.id}`);
  });

  render(
    <MyoxusUIProvider env="test">
      <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
        <DocumentReviewRequestModal
          open
          onOpenChange={vi.fn()}
          descriptor={reviewDescriptor}
          initialDocument={{
            id: "uuid-doc-a",
            externalId: "ext-doc-a",
            title: "Doc Alpha",
          }}
          lockDocument={false}
        />
      </SWRConfig>
    </MyoxusUIProvider>,
  );

  // Doc A smart defaults load.
  await screen.findByTestId("document-review-preflight-active");
  await waitFor(() =>
    expect(screen.getByTestId("member-picker-value").textContent).toBe(
      "user-bob",
    ),
  );
  expect(
    screen.getByTestId("document-review-deadline-preset-metadata"),
  ).toBeTruthy();

  // Switch to Doc B via DatabaseDocumentPicker.
  await user.click(screen.getByTestId("document-review-change-doc"));
  await user.click(
    await screen.findByTestId("database-document-picker-select-ext-doc-b"),
  );

  // Stale Doc A preflight must NOT leak; Doc B's title and suggestedReviewerId ("user-carol") must apply.
  await waitFor(() =>
    expect(
      screen.getByTestId("document-review-selected-doc-title").textContent,
    ).toBe("Doc Beta"),
  );
  await waitFor(() =>
    expect(
      (screen.getByTestId("document-review-title-input") as HTMLInputElement)
        .value,
    ).toBe("Review: Doc Beta"),
  );
  await waitFor(() =>
    expect(screen.getByTestId("member-picker-value").textContent).toBe(
      "user-carol",
    ),
  );
  expect(screen.queryByTestId("document-review-preflight-active")).toBeNull();
  expect(
    screen.queryByTestId("document-review-deadline-preset-metadata"),
  ).toBeNull();
});

test("DocumentReviewDecisionView supports 2-mode Approve with optional note, Request Changes, round-2 diff link, and Stop confirmation without a manual check button", async () => {
  const user = userEvent.setup();
  const basePlan = makePreparedPlan(
    "uuid-doc-1",
    "Review: Architecture Spec",
    "user-beta",
  );
  const pendingReview: DocumentReviewFragmentFragment = {
    ...makeReviewReceipt(basePlan, "req-round-2"),
    run: {
      ...makeReviewReceipt(basePlan, "req-round-2").run,
      id: "run-round-2",
      status: WorkspaceAutomationRunStatus.Running,
    },
    reviewTaskId: "task-review-2",
    canApprove: true,
    canRequestChanges: true,
    canStop: true,
    note: "Please verify section 3 security invariants.",
    previousReviewRunId: "run-round-1",
    reviewSnapshotId: "202",
    reviewState: DocumentReviewLifecycleState.Pending,
  };
  const previousReview: DocumentReviewFragmentFragment = {
    ...pendingReview,
    run: { ...pendingReview.run, id: "run-round-1" },
    reviewSnapshotId: "101",
    previousReviewRunId: null,
  };
  const approvedReview: DocumentReviewFragmentFragment = {
    ...pendingReview,
    run: {
      ...pendingReview.run,
      status: WorkspaceAutomationRunStatus.Succeeded,
    },
    reviewState: DocumentReviewLifecycleState.Approved,
    decision: DocumentReviewDecisionKind.Approve,
    approvalNote: "Looks solid — ready to publish.",
    decidedAt: "2026-12-28T20:00:00Z",
    canApprove: false,
    canRequestChanges: false,
    canStop: false,
    approvedVersionId: "00000000-0000-4000-8000-000000000099",
    approvedVersionHistoryId: "303",
    approvedVersionLabel: "v1.2",
    automationOutcomes: {
      startStatusOutcome: DocumentReviewStatusTransitionOutcome.Transitioned,
      startStatusKey: "in_review",
      decisionStatusOutcome: DocumentReviewStatusTransitionOutcome.Transitioned,
      decisionStatusKey: "approved",
      handoverTaskSkipped: true,
      renewedReviewDueAt: "2027-06-28T10:00:00Z",
      renewedValidUntil: null,
      validUntilPrecedesNextReview: false,
      approvalVersionOutcome: "created_and_pinned",
    },
  };

  let currentReview = pendingReview;
  let capturedDecisionInput: any = null;
  let stopCalls = 0;

  fixture.gql.mockImplementation(async ({ query, variables }) => {
    if (query === documentReviewForTaskQuery) {
      return {
        currentUser: { id: "user-alpha" },
        workspace: { id: "ws-1", documentReviewForTask: currentReview },
      };
    }
    if (query === documentReviewQuery && variables.runId === "run-round-1") {
      return {
        currentUser: { id: "user-alpha" },
        workspace: { id: "ws-1", documentReview: previousReview },
      };
    }
    if (query === documentMetadataQuery) {
      return {
        documentMetadata: {
          docId: "uuid-doc-1",
          workspaceId: "ws-1",
          fields: [
            {
              key: "status",
              reference: {
                id: "st-approved",
                key: "approved",
                label: "Approved",
                isActive: true,
              },
            },
          ],
        },
      };
    }
    if (query === decideDocumentReviewMutation) {
      capturedDecisionInput = variables.input;
      currentReview = approvedReview;
      return { decideDocumentReview: approvedReview };
    }
    if (query === stopDocumentReviewMutation) {
      stopCalls += 1;
      currentReview = {
        ...pendingReview,
        reviewState: DocumentReviewLifecycleState.Stopped,
        canApprove: false,
        canRequestChanges: false,
        canStop: false,
      };
      return { stopDocumentReview: currentReview };
    }
    throw new Error(`Unexpected query ${query.id}`);
  });

  const onChanged = vi.fn(async () => undefined);
  const onOpenHistory = vi.fn();
  render(
    <MyoxusUIProvider env="test">
      <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
        <DocumentReviewDecisionView
          databaseId="db-workspace-tasks"
          rowId="task-review-2"
          revision="rev-1"
          onChanged={onChanged}
          onOpenHistory={onOpenHistory}
        />
      </SWRConfig>
    </MyoxusUIProvider>,
  );

  // Card renders inline with semantic badge, requester note, round-2 diff link, and NO manual "Check status" button.
  await screen.findByTestId("document-review-task-card");
  expect(
    screen.queryByRole("button", { name: /check status|status prüfen/i }),
  ).toBeNull();
  const diffBtn = await screen.findByTestId("document-review-diff-previous");
  await user.click(diffBtn);
  expect(onOpenHistory).toHaveBeenCalledWith({ snapshotId: "101" }, "changes");

  // Request-changes mode requires non-empty reason.
  await user.click(
    screen.getByTestId("document-review-request-changes-toggle"),
  );
  await user.click(
    screen.getByTestId("document-review-request-changes-submit"),
  );
  expect(capturedDecisionInput).toBeNull();
  await user.click(screen.getByRole("button", { name: "Cancel" }));

  // Overflow Stop action opens confirmation modal first (no immediate stop on click).
  await user.click(screen.getByTestId("document-review-actions-trigger"));
  await user.click(await screen.findByTestId("document-review-stop-action"));
  expect(stopCalls).toBe(0);
  await user.click(await screen.findByTestId("confirm-modal-cancel"));
  expect(stopCalls).toBe(0);

  // Approve with optional approval note persists `note` and renders version link + status/renewal outcomes.
  await user.click(screen.getByTestId("document-review-add-approval-note"));
  await user.type(
    await screen.findByTestId("document-review-approval-note-input"),
    "Looks solid — ready to publish.",
  );
  await user.click(screen.getByTestId("document-review-approve-submit"));

  await waitFor(() => expect(capturedDecisionInput).not.toBeNull());
  expect(capturedDecisionInput.decision).toBe(
    DocumentReviewDecisionKind.Approve,
  );
  expect(capturedDecisionInput.note).toBe("Looks solid — ready to publish.");
  expect(capturedDecisionInput.reason).toBeNull();
  expect(onChanged).toHaveBeenCalled();

  const versionBtn = await screen.findByTestId("document-review-open-version");
  await user.click(versionBtn);
  expect(onOpenHistory).toHaveBeenCalledWith(
    {
      snapshotId: "303",
      versionId: "00000000-0000-4000-8000-000000000099",
    },
    "preview",
  );
  expect(screen.getByTestId("document-review-outcome-renewed")).not.toBeNull();
});

test("DocumentReviewDecisionView renders distinct guidance for all 6 reason codes, SOURCE_CHANGED diff/restart CTAs, and revision follow-up callout", async () => {
  const user = userEvent.setup();
  const basePlan = makePreparedPlan(
    "uuid-doc-1",
    "Review: Ops Runbook",
    "user-beta",
  );
  const invalidatedReview: DocumentReviewFragmentFragment = {
    ...makeReviewReceipt(basePlan, "req-invalidated"),
    reviewTaskId: "task-review-inv",
    reviewSnapshotId: "555",
    reviewState: DocumentReviewLifecycleState.Invalidated,
    reasonCode: "DOCUMENT_REVIEW_SOURCE_CHANGED",
    sourceChangedSinceStart: true,
    canApprove: false,
    canRequestChanges: false,
    canStop: false,
  };
  const revisionReview: DocumentReviewFragmentFragment = {
    ...makeReviewReceipt(basePlan, "req-changes"),
    reviewTaskId: "task-review-orig",
    followUpTaskId: "task-revision-1",
    followUpTaskAvailable: true,
    reviewState: DocumentReviewLifecycleState.ChangesRequested,
    decision: DocumentReviewDecisionKind.RequestChanges,
    reason: "Please clarify rollback steps in section 4.",
    // Author editing the document to address feedback sets sourceChangedSinceStart / reasonCode on the server,
    // which must NEVER render a contradictory invalidation warning on a ChangesRequested revision task.
    reasonCode: "DOCUMENT_REVIEW_SOURCE_CHANGED",
    sourceChangedSinceStart: true,
    canApprove: false,
    canRequestChanges: false,
    canStop: false,
  };

  let activeRow = "task-review-inv";
  fixture.gql.mockImplementation(async ({ query }) => {
    if (query === documentReviewForTaskQuery) {
      return {
        currentUser: { id: "user-alpha" },
        workspace: {
          id: "ws-1",
          documentReviewForTask:
            activeRow === "task-review-inv"
              ? invalidatedReview
              : revisionReview,
        },
      };
    }
    throw new Error(`Unexpected query ${query.id}`);
  });

  // Verify all 6 reason codes map to distinct non-empty titles & descriptions.
  const allCodes = [
    "DOCUMENT_REVIEW_SOURCE_CHANGED",
    "DOCUMENT_REVIEW_EXPIRED",
    "DOCUMENT_REVIEW_TASK_REASSIGNED",
    "DOCUMENT_REVIEW_TASK_COMPLETED_OUTSIDE_DECISION",
    "DOCUMENT_REVIEW_SOURCE_UNAVAILABLE",
    "DOCUMENT_REVIEW_TASK_UNAVAILABLE",
  ];
  const mockI18n = new Proxy(
    {},
    { get: (_, key) => () => String(key) },
  ) as unknown as Parameters<typeof documentReviewReasonCopy>[0];
  const titles = new Set(
    allCodes.map((code) => {
      const copy = documentReviewReasonCopy(mockI18n, code);
      expect(copy.title).not.toBe(
        "com.myoxus.database.setup.status.unavailable",
      );
      expect(copy.description).not.toBe("");
      return copy.title;
    }),
  );
  expect(titles.size).toBe(6);

  const onOpenHistory = vi.fn();
  const { rerender } = render(
    <MyoxusUIProvider env="test">
      <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
        <DocumentReviewDecisionView
          databaseId="db-workspace-tasks"
          rowId="task-review-inv"
          revision="rev-inv"
          onChanged={vi.fn(async () => undefined)}
          onOpenHistory={onOpenHistory}
        />
      </SWRConfig>
    </MyoxusUIProvider>,
  );

  // SOURCE_CHANGED shows both "View changes" (diff) and "Restart review".
  const reasonNotice = await screen.findByTestId(
    "document-review-reason-notice",
  );
  expect(reasonNotice.getAttribute("data-reason-code")).toBe(
    "DOCUMENT_REVIEW_SOURCE_CHANGED",
  );
  await user.click(screen.getByTestId("document-review-view-changes"));
  expect(onOpenHistory).toHaveBeenCalledWith({ snapshotId: "555" }, "changes");
  expect(screen.getByTestId("document-review-restart")).not.toBeNull();

  // Revision follow-up task displays reviewer feedback callout + Re-submit CTA.
  activeRow = "task-revision-1";
  rerender(
    <MyoxusUIProvider env="test">
      <SWRConfig value={{ provider: () => new Map(), dedupingInterval: 0 }}>
        <DocumentReviewDecisionView
          databaseId="db-workspace-tasks"
          rowId="task-revision-1"
          revision="rev-followup"
          onChanged={vi.fn(async () => undefined)}
          onOpenHistory={onOpenHistory}
        />
      </SWRConfig>
    </MyoxusUIProvider>,
  );
  // Revision follow-up task displays reviewer feedback callout + Re-submit CTA,
  // and suppresses any spurious invalidation banner even after the author edits the document.
  const callout = await screen.findByTestId("document-review-revision-callout");
  expect(callout.textContent).toContain(
    "Please clarify rollback steps in section 4.",
  );
  expect(screen.queryByTestId("document-review-reason-notice")).toBeNull();
  expect(screen.getByTestId("document-review-resubmit")).not.toBeNull();
  expect(
    screen.getByTestId("document-review-revision-open-source"),
  ).not.toBeNull();
});
