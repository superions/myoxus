// SPDX-License-Identifier: AGPL-3.0-or-later
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import {
  InlineMemberList,
  MemberSelectorInline,
} from "@myoxus/core/components/member-selector";
import { historySearch } from "@myoxus/core/modules/doc-versioning/history-navigation";
import { GuardService } from "@myoxus/core/modules/permissions";
import { GlobalState } from "@myoxus/core/modules/storage";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import {
  AssistantInputTarget,
  AssistantValueType,
  DocumentReviewDecisionKind,
  DocumentReviewLifecycleState,
  DocumentReviewStatusTransitionOutcome,
  WorkspaceAutomationRunOrigin,
  decideDocumentReviewMutation,
  documentMetadataQuery,
  documentReviewForTaskQuery,
  documentReviewQuery,
  retryDocumentReviewMutation,
  stopDocumentReviewMutation,
  type AssistantPackageFragmentFragment,
  type DecideDocumentReviewInput,
  type DocumentReviewFragmentFragment,
  type PreparedDocumentReviewFragmentFragment,
  type PreparedTaskHandoverFragmentFragment,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  AlertTriangleIcon,
  BanIcon,
  CheckCircle2Icon,
  EditIcon,
  ExternalLinkIcon,
  FileClockIcon,
  FileTextIcon,
  HistoryIcon,
  MessageSquareTextIcon,
  MoreHorizontalIcon,
  RefreshCwIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Button,
  Card,
  DataList,
  Divider,
  FormRow,
  FormSelect,
  Group,
  IconButton,
  InlineActionButton,
  Loading,
  Menu,
  MenuItem,
  MenuPanel,
  Modal,
  MyoxusText,
  Notice,
  Stack,
  Textarea,
  useConfirmModal,
} from "@myoxus/ui-facade";
import { LocalizedDateTimeInput } from "@myoxus/ui-facade/dates";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import {
  DatabaseDocumentPicker,
  type DocumentPickerDocument,
} from "../document-picker";
import { formatDateTime } from "../model";
import { classifyDatabaseError } from "../route-state";
import type { DatabaseChangeHandler } from "../shared";
import type { AssistantInputAdapter } from "../presentation/renderer";
import {
  assistantText,
  assistantValue,
  type AssistantAnswers,
} from "../presentation/values";
import {
  databaseWallTimeToInstant,
  databaseZonedDateTime,
} from "../shared/schedule";
import { useTaskFreshness } from "../tasks/use-task-freshness";
import { openDatabaseDialogAfterMenuClose } from "../view-controls";
import {
  useTaskDestinations,
  useTaskIdentity,
} from "../tasks/use-workspace-tasks";
import {
  readConfirmedAssistantAttempt,
  saveConfirmedAssistantAttempt,
} from "./context-documents-attempt";
import { notifyDocumentReviewsChanged } from "./document-review-client";
import {
  DocumentReviewRequestModal,
  formatRelativeDeadline,
} from "./document-review-request-modal";

const APPROVAL_NOTE_MAX_BYTES = 8192;
const CHANGE_REASON_MAX_BYTES = 65536;
const URGENT_DEADLINE_WINDOW_MS = 48 * 60 * 60 * 1000;

const RECOGNIZED_REVIEW_REASON_CODES = new Set([
  "DOCUMENT_REVIEW_SOURCE_CHANGED",
  "DOCUMENT_REVIEW_EXPIRED",
  "DOCUMENT_REVIEW_TASK_REASSIGNED",
  "DOCUMENT_REVIEW_TASK_COMPLETED_OUTSIDE_DECISION",
  "DOCUMENT_REVIEW_SOURCE_UNAVAILABLE",
  "DOCUMENT_REVIEW_TASK_UNAVAILABLE",
]);

const RECOVERABLE_REVIEW_REASON_CODES = new Set([
  "DOCUMENT_REVIEW_SOURCE_CHANGED",
  "DOCUMENT_REVIEW_EXPIRED",
  "DOCUMENT_REVIEW_TASK_REASSIGNED",
  "DOCUMENT_REVIEW_TASK_COMPLETED_OUTSIDE_DECISION",
  "DOCUMENT_REVIEW_TASK_UNAVAILABLE",
]);

const REVIEW_DATA_LIST_STYLES = {
  root: {
    margin: 0,
    display: "grid",
    gridTemplateColumns: "fit-content(38%) minmax(0, 1fr)",
    columnGap: "var(--mantine-spacing-sm)",
    rowGap: "var(--mantine-spacing-xs)",
  },
  item: {
    display: "contents",
  },
  itemLabel: {
    minWidth: 0,
    overflowWrap: "break-word" as const,
  },
  itemValue: {
    minWidth: 0,
  },
};

function utf8ByteLength(value: string): number {
  return new TextEncoder().encode(value).length;
}

export type DocumentReviewBadgeTone =
  "neutral" | "success" | "warning" | "error" | "info";

/** Server-projected lifecycle state label used across TaskDetail, Banners, DocInfo & Review Hub. */
export function documentReviewStateLabel(
  t: ReturnType<typeof useI18n>,
  state: DocumentReviewLifecycleState,
): string {
  switch (state) {
    case DocumentReviewLifecycleState.Pending:
      return t["com.myoxus.database.review.state.pending"]();
    case DocumentReviewLifecycleState.Approved:
      return t["com.myoxus.database.review.state.approved"]();
    case DocumentReviewLifecycleState.ChangesRequested:
      return t["com.myoxus.database.review.state.changes-requested"]();
    case DocumentReviewLifecycleState.Expired:
      return t["com.myoxus.database.review.state.expired"]();
    case DocumentReviewLifecycleState.Invalidated:
      return t["com.myoxus.database.review.state.invalidated"]();
    case DocumentReviewLifecycleState.Stopped:
      return t["com.myoxus.database.review.state.stopped"]();
    case DocumentReviewLifecycleState.Failed:
      return t["com.myoxus.database.review.state.failed"]();
  }
}

export function documentReviewStateTone(
  state: DocumentReviewLifecycleState,
): DocumentReviewBadgeTone {
  switch (state) {
    case DocumentReviewLifecycleState.Pending:
      return "info";
    case DocumentReviewLifecycleState.Approved:
      return "success";
    case DocumentReviewLifecycleState.ChangesRequested:
    case DocumentReviewLifecycleState.Expired:
    case DocumentReviewLifecycleState.Invalidated:
      return "warning";
    case DocumentReviewLifecycleState.Stopped:
      return "neutral";
    case DocumentReviewLifecycleState.Failed:
      return "error";
  }
}

/** Complete localized guidance for all six server-owned review invalidation/expiry reason codes. */
export function documentReviewReasonCopy(
  t: ReturnType<typeof useI18n>,
  reasonCode: string,
): { title: string; description: string } {
  switch (reasonCode) {
    case "DOCUMENT_REVIEW_SOURCE_CHANGED":
      return {
        title:
          t["com.myoxus.database.review.reason-code.source-changed.title"](),
        description:
          t[
            "com.myoxus.database.review.reason-code.source-changed.description"
          ](),
      };
    case "DOCUMENT_REVIEW_EXPIRED":
      return {
        title: t["com.myoxus.database.review.reason-code.expired.title"](),
        description:
          t["com.myoxus.database.review.reason-code.expired.description"](),
      };
    case "DOCUMENT_REVIEW_TASK_REASSIGNED":
      return {
        title:
          t["com.myoxus.database.review.reason-code.task-reassigned.title"](),
        description:
          t[
            "com.myoxus.database.review.reason-code.task-reassigned.description"
          ](),
      };
    case "DOCUMENT_REVIEW_TASK_COMPLETED_OUTSIDE_DECISION":
      return {
        title:
          t[
            "com.myoxus.database.review.reason-code.task-completed-outside.title"
          ](),
        description:
          t[
            "com.myoxus.database.review.reason-code.task-completed-outside.description"
          ](),
      };
    case "DOCUMENT_REVIEW_SOURCE_UNAVAILABLE":
      return {
        title:
          t[
            "com.myoxus.database.review.reason-code.source-unavailable.title"
          ](),
        description:
          t[
            "com.myoxus.database.review.reason-code.source-unavailable.description"
          ](),
      };
    case "DOCUMENT_REVIEW_TASK_UNAVAILABLE":
      return {
        title:
          t["com.myoxus.database.review.reason-code.task-unavailable.title"](),
        description:
          t[
            "com.myoxus.database.review.reason-code.task-unavailable.description"
          ](),
      };
    default:
      return {
        title: t["com.myoxus.database.setup.status.unavailable"](),
        description: "",
      };
  }
}

export function openDocumentReviewHistory(
  workbench: WorkbenchService["workbench"] | undefined,
  sourceExternalId: string,
  options: {
    snapshotId: string;
    versionId?: string | null;
    mode: "preview" | "changes";
  },
) {
  if (!workbench) return;
  const search = historySearch("", {
    selection: {
      snapshotId: options.snapshotId,
      ...(options.versionId ? { versionId: options.versionId } : {}),
    },
    mode: options.mode,
  });
  workbench.open(`/${sourceExternalId}${search}`, { at: "tail" });
}

export type DocumentReviewGuardChoice = "formal" | "proceed" | "cancel";

export interface DocumentReviewGuardHandle {
  promise: Promise<DocumentReviewGuardChoice>;
  cancel: () => void;
}

// Tracks the currently active guard modal settlement callback so that closing
// or replacing the managed confirm modal always settles the awaiting Promise
// synchronously instead of wedging callers when Mantine suppresses onOpenChange.
let activeReviewGuardCancel: (() => void) | null = null;

/**
 * Shared confirmation modal guarding active formal review tasks against
 * accidental manual completion, archiving, or reassignment across TaskDetail,
 * `/tasks` List, and Kanban. Escape/Close/cancel/replacement always resolves
 * `"cancel"` safely without mutating, and `"formal"` suppresses exit-transition
 * focus theft back to the triggering control.
 */
export function openDocumentReviewMutationGuard({
  openConfirmModal,
  closeConfirmModal,
  t,
  returnFocusRef,
}: {
  openConfirmModal: ReturnType<typeof useConfirmModal>["openConfirmModal"];
  closeConfirmModal: ReturnType<typeof useConfirmModal>["closeConfirmModal"];
  t: ReturnType<typeof useI18n>;
  returnFocusRef?: RefObject<HTMLElement | null>;
}): DocumentReviewGuardHandle {
  if (activeReviewGuardCancel) {
    const previousCancel = activeReviewGuardCancel;
    activeReviewGuardCancel = null;
    previousCancel();
  }

  let settled = false;
  let resolvedChoice: DocumentReviewGuardChoice = "cancel";
  let resolvePromise!: (choice: DocumentReviewGuardChoice) => void;
  const opener =
    returnFocusRef?.current ??
    (typeof document !== "undefined" &&
    document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null);

  const promise = new Promise<DocumentReviewGuardChoice>((resolve) => {
    resolvePromise = resolve;
  });

  const settle = (
    choice: DocumentReviewGuardChoice,
    shouldCloseModal: boolean,
  ) => {
    if (settled) return;
    settled = true;
    resolvedChoice = choice;
    if (activeReviewGuardCancel === cancelWithoutClose) {
      activeReviewGuardCancel = null;
    }
    if (shouldCloseModal) {
      closeConfirmModal();
    }
    resolvePromise(choice);
  };

  const cancelWithoutClose = () => settle("cancel", false);
  const cancel = () => settle("cancel", true);
  activeReviewGuardCancel = cancelWithoutClose;

  openConfirmModal({
    title: t["com.myoxus.database.review.guard.title"](),
    description: t["com.myoxus.database.review.guard.description"](),
    width: "md",
    onCancel: false,
    returnFocus: false,
    onOpenChange: (open) => {
      if (!open) settle("cancel", false);
    },
    onExitTransitionEnd: () => {
      settle("cancel", false);
      if (resolvedChoice !== "formal") {
        const active =
          typeof document !== "undefined" ? document.activeElement : null;
        const target = returnFocusRef?.current ?? opener;
        if (target?.isConnected && (!active || active === document.body)) {
          target.focus();
        }
      }
    },
    customConfirmButton: () => (
      <>
        <Button
          type="button"
          variant="error"
          data-testid="document-review-guard-proceed"
          onClick={() => settle("proceed", true)}
        >
          {t["com.myoxus.database.review.guard.proceed"]()}
        </Button>
        <Button
          type="button"
          variant="primary"
          data-autofocus
          data-testid="document-review-guard-formal"
          onClick={() => settle("formal", true)}
        >
          {t["com.myoxus.database.review.guard.formal"]()}
        </Button>
      </>
    ),
  });

  return { promise, cancel };
}

/** Convenience Promise wrapper around `openDocumentReviewMutationGuard`. */
export function confirmDocumentReviewMutationGuard(args: {
  openConfirmModal: ReturnType<typeof useConfirmModal>["openConfirmModal"];
  closeConfirmModal: ReturnType<typeof useConfirmModal>["closeConfirmModal"];
  t: ReturnType<typeof useI18n>;
  returnFocusRef?: RefObject<HTMLElement | null>;
}): Promise<DocumentReviewGuardChoice> {
  return openDocumentReviewMutationGuard(args).promise;
}

function transportFields(value: unknown): Map<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value))
    throw new Error("Invalid confirmed review answers");
  return new Map(Object.entries(value));
}

/** Rehydrate only confirmed transport values for an explicit same-key edit.
 * This does not infer facts, restore a server receipt, or validate admission. */
export function nativeTaskAnswersFromTransport(
  descriptor: AssistantPackageFragmentFragment,
  payload: unknown,
): AssistantAnswers {
  const fields = transportFields(payload);
  if (
    [...fields.keys()].some(
      (key) => !descriptor.inputs.some((input) => input.id === key),
    )
  )
    throw new Error("Unknown confirmed review input");
  const answers: Record<string, ReturnType<typeof assistantValue>> = {};
  for (const input of descriptor.inputs) {
    if (!fields.has(input.id)) continue;
    const wire = transportFields(fields.get(input.id));
    if (
      wire.get("kind") !==
      input.valueType[0].toLowerCase() + input.valueType.slice(1)
    )
      throw new Error("Invalid confirmed review input kind");
    const value = wire.get("value");
    switch (input.valueType) {
      case AssistantValueType.TaskReferences:
        if (!Array.isArray(value))
          throw new Error("Invalid confirmed prerequisite Tasks");
        answers[input.id] = assistantValue(input.valueType, {
          taskReferences: value.map((reference) => {
            const fields = transportFields(reference);
            const databaseId = fields.get("databaseId"),
              rowId = fields.get("rowId");
            if (typeof databaseId !== "string" || typeof rowId !== "string")
              throw new Error("Invalid confirmed Task reference");
            return { databaseId, rowId };
          }),
        });
        break;
      case AssistantValueType.Document:
        if (typeof value !== "string")
          throw new Error("Invalid confirmed document");
        answers[input.id] = assistantValue(input.valueType, {
          documentId: value,
        });
        break;
      case AssistantValueType.Text:
        if (typeof value !== "string")
          throw new Error("Invalid confirmed title");
        answers[input.id] = assistantValue(input.valueType, { text: value });
        break;
      case AssistantValueType.Boolean:
        if (typeof value !== "boolean")
          throw new Error("Invalid confirmed boolean option");
        answers[input.id] = assistantValue(input.valueType, { boolean: value });
        break;
      case AssistantValueType.DatabaseDestination:
        if (typeof value !== "string")
          throw new Error("Invalid confirmed destination");
        answers[input.id] = assistantValue(input.valueType, {
          databaseId: value,
        });
        break;
      case AssistantValueType.Members:
        if (
          !Array.isArray(value) ||
          !value.every((id): id is string => typeof id === "string")
        )
          throw new Error("Invalid confirmed reviewer");
        answers[input.id] = assistantValue(input.valueType, {
          memberIds: value,
        });
        break;
      case AssistantValueType.DateTime: {
        const date = transportFields(value);
        const start = date.get("start"),
          end = date.get("end"),
          allDay = date.get("allDay"),
          timeZone = date.get("timeZone");
        if (
          typeof start !== "string" ||
          !Number.isFinite(Date.parse(start)) ||
          (end !== null && typeof end !== "string") ||
          typeof allDay !== "boolean" ||
          typeof timeZone !== "string"
        )
          throw new Error("Invalid confirmed deadline");
        new Intl.DateTimeFormat("en", { timeZone }).format(new Date(start));
        answers[input.id] = assistantValue(input.valueType, {
          dateTime: { start, end, allDay, timeZone },
        });
        break;
      }
      default:
        throw new Error("Unsupported confirmed review input");
    }
  }
  return answers;
}

function ReviewDocumentInput({
  input,
  value,
  disabled,
  onChange,
  error,
}: AssistantInputAdapter) {
  const owner = useTaskIdentity();
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const [selected, setSelected] = useState<DocumentPickerDocument>();
  return (
    <FormRow
      data-assistant-input={input.id}
      tabIndex={-1}
      label={assistantText(input.label, t.language)}
      error={error}
    >
      <Button disabled={disabled} onClick={() => setOpen(true)}>
        {selected && selected.id === value?.documentId
          ? selected.title
          : assistantText(input.label, t.language)}
      </Button>
      <DatabaseDocumentPicker
        open={open}
        onOpenChange={setOpen}
        workspaceId={owner.workspace.id}
        currentDocumentId={null}
        onSelect={(doc) => {
          setSelected(doc);
          onChange(
            assistantValue(AssistantValueType.Document, { documentId: doc.id }),
          );
        }}
      />
    </FormRow>
  );
}

function ReviewDestinationInput({
  input,
  value,
  disabled,
  onChange,
  error,
}: AssistantInputAdapter) {
  const t = useI18n();
  const choices = useTaskDestinations();
  return (
    <FormSelect
      data-assistant-input={input.id}
      label={assistantText(input.label, t.language)}
      error={
        error ??
        (choices.destinationError
          ? t["com.myoxus.database.row_detail.unavailable"]()
          : undefined)
      }
      disabled={disabled || Boolean(choices.destinationError)}
      value={
        value?.databaseId ?? choices.defaultDestination?.databaseId ?? null
      }
      allowDeselect={false}
      data={choices.readyDestinations.map((destination) => ({
        value: destination.databaseId,
        label: destination.workspaceTasks
          ? t["com.myoxus.database.tasks.workspace-tasks"]()
          : destination.title,
      }))}
      onChange={(databaseId) =>
        onChange(
          databaseId
            ? assistantValue(AssistantValueType.DatabaseDestination, {
                databaseId,
              })
            : undefined,
        )
      }
    />
  );
}

function ReviewDeadlineInput({
  input,
  value,
  disabled,
  onChange,
  error,
}: AssistantInputAdapter) {
  const t = useI18n();
  const regional = useRegionalPreferences();
  const zone = value?.dateTime?.timeZone ?? regional.timezone;
  const start = value?.dateTime?.start;
  const [wallTime, setWallTime] = useState<string | null>(() =>
    start ? databaseZonedDateTime(start, zone) : null,
  );
  useEffect(() => {
    setWallTime(start ? databaseZonedDateTime(start, zone) : null);
  }, [start, zone]);
  return (
    <FormRow
      data-assistant-input={input.id}
      tabIndex={-1}
      label={assistantText(input.label, t.language)}
      error={error}
      help={zone}
    >
      <LocalizedDateTimeInput
        aria-label={assistantText(input.label, t.language)}
        locale={t.language}
        disabled={disabled}
        clearable
        value={wallTime}
        onChange={(next) => {
          const wall = typeof next === "string" ? next : null;
          setWallTime(wall);
          if (!wall) {
            onChange(undefined);
            return;
          }
          const instant = databaseWallTimeToInstant(wall, zone);
          if (instant)
            onChange(
              assistantValue(AssistantValueType.DateTime, {
                dateTime: {
                  start: instant,
                  end: null,
                  allDay: false,
                  timeZone: zone,
                },
              }),
            );
          else onChange(undefined);
        }}
      />
    </FormRow>
  );
}

/** Native adapters retain one shared descriptor/form owner; values are facts,
 * never inferred document access, assignments or a replacement deadline. */
export function documentReviewInput(props: AssistantInputAdapter) {
  switch (props.input.target) {
    case AssistantInputTarget.SourceDocument:
      return <ReviewDocumentInput {...props} />;
    case AssistantInputTarget.Destination:
      return <ReviewDestinationInput {...props} />;
    case AssistantInputTarget.Deadline:
      return <ReviewDeadlineInput {...props} />;
    case AssistantInputTarget.Assignees:
    case AssistantInputTarget.Reviewer:
      return <ReviewReviewerInput {...props} />;
    default:
      return undefined;
  }
}

function ReviewReviewerInput({
  input,
  value,
  disabled,
  onChange,
  error,
}: AssistantInputAdapter) {
  const t = useI18n();
  return (
    <FormRow
      data-assistant-input={input.id}
      tabIndex={-1}
      label={assistantText(input.label, t.language)}
      error={error}
    >
      <MemberSelectorInline
        selectionMode="single"
        selected={value?.memberIds ?? []}
        readonly={disabled}
        placeholder={t["com.myoxus.database.cell.empty"]()}
        onChange={(memberIds) =>
          onChange(assistantValue(AssistantValueType.Members, { memberIds }))
        }
      />
    </FormRow>
  );
}

function deadlineLabel(
  plan:
    | PreparedDocumentReviewFragmentFragment
    | PreparedTaskHandoverFragmentFragment,
  language: string,
  regional: ReturnType<typeof useRegionalPreferences>,
) {
  const zone = plan.deadlineTimeZone;
  return `${formatDateTime(plan.deadlineAt, language, { ...regional, timezone: zone })} (${zone})`;
}

export function DocumentTaskPlan({
  plan,
  onOpenSource,
  sourceAvailable = true,
}: {
  plan:
    | PreparedDocumentReviewFragmentFragment
    | PreparedTaskHandoverFragmentFragment;
  onOpenSource: () => void;
  sourceAvailable?: boolean;
}) {
  const t = useI18n();
  const regional = useRegionalPreferences();
  const destinations = useTaskDestinations();
  const destination = destinations.readyDestinations.find(
    (item) => item.databaseId === plan.destinationDatabaseId,
  );
  return (
    <Stack data-testid="document-review-plan">
      {!plan.executionAvailable ? (
        <Notice tone="warning">
          {t["com.myoxus.database.setup.status.unavailable"]()}
        </Notice>
      ) : null}
      <MyoxusText>{plan.title}</MyoxusText>
      <Button
        variant="secondary"
        disabled={!sourceAvailable}
        onClick={onOpenSource}
      >
        {t["com.myoxus.database.review.open-source"]()}
      </Button>
      <MemberSelectorInline
        readonly
        selectionMode="single"
        selected={["reviewerId" in plan ? plan.reviewerId : plan.responsibleId]}
        onChange={() => {}}
      />
      <MyoxusText>
        {destination
          ? destination.workspaceTasks
            ? t["com.myoxus.database.tasks.workspace-tasks"]()
            : destination.title
          : t["com.myoxus.database.row_detail.unavailable"]()}
      </MyoxusText>
      <MyoxusText>{deadlineLabel(plan, t.language, regional)}</MyoxusText>
    </Stack>
  );
}

export function DocumentReviewResults({
  view,
  current,
  showSource = true,
  currentRowId,
  onOpenDoc,
  onOpenTask,
}: {
  view: DocumentReviewFragmentFragment;
  current: () => boolean;
  showSource?: boolean;
  currentRowId?: string;
  onOpenDoc?: (docId: string) => void;
  onOpenTask?: (databaseId: string, rowId: string) => void;
}) {
  const t = useI18n();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const openTask = (rowId: string) => {
    if (!current()) return;
    if (onOpenTask) {
      onOpenTask(view.acceptedPlan.destinationDatabaseId, rowId);
      return;
    }
    workbench?.open(
      `/tasks?${new URLSearchParams({ databaseId: view.acceptedPlan.destinationDatabaseId, rowId })}`,
      { at: "tail" },
    );
  };
  const showReviewTask =
    view.reviewTaskAvailable && view.reviewTaskId !== currentRowId;
  const showFollowUpTask =
    view.followUpTaskAvailable && view.followUpTaskId !== currentRowId;
  const showSourceButton = showSource && view.sourceAvailable;
  if (!showSourceButton && !showReviewTask && !showFollowUpTask) return null;
  return (
    <Group gap="xs" wrap="wrap">
      {showSourceButton ? (
        <Button
          variant="secondary"
          size="sm"
          prefix={<ExternalLinkIcon />}
          onClick={() => {
            if (!current()) return;
            if (onOpenDoc) onOpenDoc(view.acceptedPlan.sourceExternalId);
            else
              workbench?.openDoc(view.acceptedPlan.sourceExternalId, {
                at: "tail",
              });
          }}
        >
          {t["com.myoxus.database.review.open-source"]()}
        </Button>
      ) : null}
      {showReviewTask ? (
        <Button
          variant="secondary"
          size="sm"
          prefix={<ExternalLinkIcon />}
          onClick={() => openTask(view.reviewTaskId)}
        >
          {t["com.myoxus.database.review.open-task"]()}
        </Button>
      ) : null}
      {showFollowUpTask ? (
        <Button
          variant="secondary"
          size="sm"
          prefix={<ExternalLinkIcon />}
          onClick={() => openTask(view.followUpTaskId)}
        >
          {t["com.myoxus.database.review.open-follow-up"]()}
        </Button>
      ) : null}
    </Group>
  );
}

function validateDecision(input: DecideDocumentReviewInput) {
  if (
    !input ||
    typeof input.runId !== "string" ||
    !input.runId ||
    typeof input.waitId !== "string" ||
    !input.waitId ||
    typeof input.requestId !== "string" ||
    !input.requestId ||
    typeof input.expectedDocumentRevision !== "string" ||
    !input.expectedDocumentRevision ||
    !Number.isSafeInteger(input.expectedTaskEditRevision) ||
    !Number.isSafeInteger(input.expectedStatusEditRevision) ||
    ![
      DocumentReviewDecisionKind.Approve,
      DocumentReviewDecisionKind.RequestChanges,
    ].includes(input.decision) ||
    (input.decision === DocumentReviewDecisionKind.RequestChanges &&
      (typeof input.reason !== "string" ||
        !input.reason.trim() ||
        utf8ByteLength(input.reason) > CHANGE_REASON_MAX_BYTES ||
        input.note != null)) ||
    (input.decision === DocumentReviewDecisionKind.Approve &&
      (input.reason != null ||
        (input.note != null &&
          (typeof input.note !== "string" ||
            utf8ByteLength(input.note) > APPROVAL_NOTE_MAX_BYTES))))
  )
    throw new Error("Invalid confirmed review decision");
}

/** Deliberate presentation shares the inline owner's draft and durable attempt. */
export type DocumentReviewTaskPresentation = {
  open: boolean;
  onClose: () => void;
  onAvailable: (available: boolean) => void;
  returnFocusRef: RefObject<HTMLButtonElement | null>;
};

export interface DocumentReviewDecisionViewProps {
  /** Task-scoped lookup (used by TaskDetail / DatabaseRowDetailPeek). */
  databaseId?: string;
  rowId?: string;
  revision?: string;
  /** Run-scoped lookup (used by on-document decision modal, DocInfo, Review Hub). */
  runId?: string;
  initialReview?: DocumentReviewFragmentFragment | null;
  onChanged: DatabaseChangeHandler;
  /** Render inside an elevated Card (`"card"`, default for inline TaskDetail) or plain Stack (`"plain"`, inside modals). */
  variant?: "card" | "plain";
  /** Embedded document metadata/modals already expose their source; Task hosts retain the clickable document row. */
  showSource?: boolean;
  /** Incrementing token to scroll to and focus the formal decision controls. */
  focusDecisionRequest?: number;
  onDecisionFocused?: (request: number) => void;
  /** Notifies host (e.g. ManagedDatabaseRowDetailBody) of the loaded canonical review without extra queries. */
  onReviewLoaded?: (review: DocumentReviewFragmentFragment | null) => void;
  onOpenDoc?: (docId: string) => void;
  onOpenTask?: (databaseId: string, rowId: string) => void;
  onOpenShare?: () => void;
  onOpenHistory?: (
    selection: { snapshotId: string; versionId?: string | null },
    mode: "preview" | "changes",
  ) => void;
  onCreatedReview?: (review: DocumentReviewFragmentFragment) => void;
  /** Optional external handler so modal hosts can close themselves before opening the request modal (zero nested modals). */
  onRequestResubmit?: (review: DocumentReviewFragmentFragment) => void;
  presentation?: DocumentReviewTaskPresentation;
}

/**
 * Unified formal document review decision & lifecycle component (`DRV10-08`+).
 * Consumes native decision authority, renders localized reason-code guidance
 * and automation outcomes, and stays reusable across TaskDetail, on-document
 * decision modals, DocInfo, and the Review Hub.
 */
export function DocumentReviewDecisionView(
  props: DocumentReviewDecisionViewProps,
) {
  const owner = useTaskIdentity();
  const scopeKey = props.runId
    ? `run:${props.runId}`
    : `task:${props.databaseId ?? ""}:${props.rowId ?? ""}`;
  const identity = JSON.stringify([owner.identity, scopeKey]);
  const canLoad = Boolean(
    owner.server &&
    owner.account &&
    owner.availability.status === "available" &&
    (props.runId || (props.databaseId && props.rowId)),
  );
  const onReviewLoadedRef = useRef(props.onReviewLoaded);
  onReviewLoadedRef.current = props.onReviewLoaded;
  useEffect(() => {
    if (!canLoad) onReviewLoadedRef.current?.(null);
  }, [canLoad, identity]);
  if (!canLoad) {
    return null;
  }
  return <DocumentReviewDecisionOwner key={identity} {...props} />;
}

/** Inline TaskDetail / DatabaseRowDetailPeek card wrapper. */
export function DocumentReviewTaskCard(
  props: Omit<DocumentReviewDecisionViewProps, "variant">,
) {
  return <DocumentReviewDecisionView {...props} variant="card" />;
}

/** The assigned review Task consumes native decision authority, not Automation
 * management permissions or a generic engine-signal endpoint. */
export function DocumentReviewTask({
  databaseId,
  rowId,
  revision,
  onChanged,
  presentation,
  showSource = true,
  focusDecisionRequest,
  onDecisionFocused,
  onReviewLoaded,
  onOpenDoc,
  onOpenTask,
  onOpenHistory,
}: {
  databaseId: string;
  rowId: string;
  revision: string;
  onChanged: DatabaseChangeHandler;
  presentation?: DocumentReviewTaskPresentation;
  /** Embedded document metadata already exposes its source; Task hosts retain the link. */
  showSource?: boolean;
  focusDecisionRequest?: number;
  onDecisionFocused?: (request: number) => void;
  onReviewLoaded?: (review: DocumentReviewFragmentFragment | null) => void;
  onOpenDoc?: (docId: string) => void;
  onOpenTask?: (databaseId: string, rowId: string) => void;
  onOpenHistory?: (
    selection: { snapshotId: string; versionId?: string | null },
    mode: "preview" | "changes",
  ) => void;
}) {
  return (
    <DocumentReviewDecisionView
      databaseId={databaseId}
      rowId={rowId}
      revision={revision}
      onChanged={onChanged}
      presentation={presentation}
      variant={presentation ? "plain" : "card"}
      showSource={showSource}
      focusDecisionRequest={focusDecisionRequest}
      onDecisionFocused={onDecisionFocused}
      onReviewLoaded={onReviewLoaded}
      onOpenDoc={onOpenDoc}
      onOpenTask={onOpenTask}
      onOpenHistory={onOpenHistory}
    />
  );
}

type DecisionMode = "idle" | "approve-note" | "request-changes";

function DocumentReviewDecisionOwner({
  databaseId,
  rowId,
  revision,
  runId,
  initialReview,
  onChanged,
  variant = "card",
  showSource = true,
  focusDecisionRequest,
  onDecisionFocused,
  onReviewLoaded,
  onOpenDoc,
  onOpenTask,
  onOpenShare,
  onOpenHistory,
  onCreatedReview,
  onRequestResubmit,
  presentation,
}: DocumentReviewDecisionViewProps) {
  const owner = useTaskIdentity();
  const t = useI18n();
  const regional = useRegionalPreferences();
  const state = useService(GlobalState);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const guardService = useServiceOptional(GuardService);
  const canCreate = useLiveData(guardService?.can$("Workspace_CreateDoc"));
  const { openConfirmModal, closeConfirmModal } = useConfirmModal();

  const [view, setView] = useState<
    DocumentReviewFragmentFragment | null | undefined
  >(initialReview ?? undefined);
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [submittingKind, setSubmittingKind] =
    useState<DocumentReviewDecisionKind | null>(null);
  const [decisionMode, setDecisionMode] = useState<DecisionMode>("idle");
  const [approvalNote, setApprovalNote] = useState("");
  const [reason, setReason] = useState("");
  const [required, setRequired] = useState(false);
  const [attempt, setAttempt] = useState<DecideDocumentReviewInput>();
  const [editing, setEditing] = useState(false);
  const [storageReady, setStorageReady] = useState(false);
  const [clockNowMs, setClockNowMs] = useState<number>(() => Date.now());
  const [previousSnapshotId, setPreviousSnapshotId] = useState<string | null>(
    null,
  );
  const [liveStatusLabel, setLiveStatusLabel] = useState<{
    key: string;
    label: string;
  } | null>(null);
  const [resubmitOpen, setResubmitOpen] = useState(false);

  const alive = useRef(true);
  const valid = useRef(true);
  const flight = useRef(false);
  const hasResolvedReviewRef = useRef(false);
  const pendingRevisionReload = useRef(false);
  const stopConfirmOpenRef = useRef(false);
  const sequence = useRef(0);
  const rootRef = useRef<HTMLDivElement>(null);
  const actionsTriggerRef = useRef<HTMLButtonElement>(null);
  const approveButtonRef = useRef<HTMLButtonElement>(null);
  const approvalNoteRef = useRef<HTMLTextAreaElement>(null);
  const reasonRef = useRef<HTMLTextAreaElement>(null);
  const resubmitTriggerRef = useRef<HTMLButtonElement>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  const consumedFocusRequest = useRef<number | undefined>(undefined);

  const current = useCallback(() => alive.current && valid.current, []);
  const keyScope = runId ? ["run", runId] : ["task", databaseId, rowId];
  const key = `document-review:decision:${JSON.stringify([owner.server?.id, owner.account?.id, owner.workspace.id, ...keyScope])}`;

  const onReviewLoadedRef = useRef(onReviewLoaded);
  onReviewLoadedRef.current = onReviewLoaded;

  useEffect(() => {
    alive.current = true;
    const sub = owner.server?.account$.subscribe((account) => {
      if (account?.id !== owner.account?.id) {
        valid.current = false;
        if (stopConfirmOpenRef.current) {
          stopConfirmOpenRef.current = false;
          closeConfirmModal();
        }
        setResubmitOpen(false);
        setView(undefined);
        setStorageReady(false);
        setFailed(true);
        onReviewLoadedRef.current?.(null);
      }
    });
    return () => {
      alive.current = false;
      sub?.unsubscribe();
      if (stopConfirmOpenRef.current) {
        stopConfirmOpenRef.current = false;
        closeConfirmModal();
      }
    };
  }, [owner.server, owner.account?.id, closeConfirmModal]);

  const accept = useCallback(
    (value: DocumentReviewFragmentFragment, expectedRunId?: string) => {
      if (!current()) return;
      if (
        value.run.workspaceId !== owner.workspace.id ||
        value.run.origin !== WorkspaceAutomationRunOrigin.DocumentReview ||
        !value.run.requestId ||
        (expectedRunId && value.run.id !== expectedRunId) ||
        (runId && value.run.id !== runId) ||
        (!runId &&
          rowId &&
          value.reviewTaskId !== rowId &&
          value.followUpTaskId !== rowId)
      ) {
        throw new Error("Review owner changed");
      }
      setView(value);
      setFailed(false);
      hasResolvedReviewRef.current = true;
      setClockNowMs(Date.now());
      onReviewLoadedRef.current?.(value);
      if (
        value.decision != null ||
        value.reviewState !== DocumentReviewLifecycleState.Pending
      ) {
        setEditing(false);
        setDecisionMode("idle");
      }
    },
    [current, owner.workspace.id, runId, rowId],
  );

  const read = useCallback(async () => {
    const epoch = ++sequence.current;
    if (runId) {
      const response = await owner.server!.gql({
        query: documentReviewQuery,
        variables: { workspaceId: owner.workspace.id, runId },
      });
      if (!current() || epoch !== sequence.current) return undefined;
      if (
        response.currentUser?.id !== owner.account?.id ||
        response.workspace?.id !== owner.workspace.id
      ) {
        setView(undefined);
        throw new Error("Review owner unavailable");
      }
      const value = response.workspace.documentReview;
      if (value) accept(value, runId);
      else {
        setView(null);
        setFailed(false);
        hasResolvedReviewRef.current = true;
        onReviewLoadedRef.current?.(null);
      }
      return value;
    }
    const response = await owner.server!.gql({
      query: documentReviewForTaskQuery,
      variables: {
        workspaceId: owner.workspace.id,
        databaseId: databaseId!,
        rowId: rowId!,
      },
    });
    if (!current() || epoch !== sequence.current) return undefined;
    if (
      response.currentUser?.id !== owner.account?.id ||
      response.workspace?.id !== owner.workspace.id
    ) {
      setView(undefined);
      throw new Error("Review owner unavailable");
    }
    const value = response.workspace.documentReviewForTask;
    if (value) accept(value);
    else {
      setView(null);
      setFailed(false);
      hasResolvedReviewRef.current = true;
      onReviewLoadedRef.current?.(null);
    }
    return value;
  }, [
    accept,
    current,
    databaseId,
    owner.account?.id,
    owner.server,
    owner.workspace.id,
    rowId,
    runId,
  ]);

  const load = useCallback(async () => {
    const saved = await readConfirmedAssistantAttempt(
      state,
      key,
      validateDecision,
    );
    if (!current()) return;
    setAttempt(saved ?? undefined);
    const value = await read();
    if (!current()) return;
    if (saved && value && saved.runId !== value.run.id) {
      throw new Error("Confirmed review owner changed");
    }
    if (
      saved &&
      value &&
      (value.decision != null ||
        value.reviewState !== DocumentReviewLifecycleState.Pending)
    ) {
      await saveConfirmedAssistantAttempt(
        state,
        key,
        undefined,
        validateDecision,
      );
      if (!current()) return;
      setAttempt(undefined);
      if (value.decision != null) {
        await onChanged();
        if (!current()) return;
      }
    }
    setStorageReady(true);
  }, [current, key, onChanged, read, state]);

  const loadRef = useRef(load);
  loadRef.current = load;

  useEffect(() => {
    if (flight.current) {
      pendingRevisionReload.current = true;
      return;
    }
    let active = true;
    void loadRef.current().catch((error) => {
      if (active && current()) {
        const denied = ["forbidden", "missing"].includes(
          classifyDatabaseError(error),
        );
        if (denied) {
          setView(undefined);
        }
        if (denied || !hasResolvedReviewRef.current) {
          onReviewLoadedRef.current?.(null);
        }
        setFailed(true);
      }
    });
    return () => {
      active = false;
    };
  }, [state, key, current, revision]);

  // Automatic live refresh when a review is mounted (socket task hints + window focus while pending).
  const targetDatabaseId =
    view?.acceptedPlan.destinationDatabaseId ?? databaseId;
  useTaskFreshness(
    owner,
    async () => {
      if (!current() || flight.current) return;
      await read();
    },
    (message) =>
      message.workspaceId === owner.workspace.id &&
      (!targetDatabaseId || message.databaseId === targetDatabaseId),
    Boolean(view && owner.server?.config$),
  );

  useEffect(() => {
    if (view?.reviewState !== DocumentReviewLifecycleState.Pending) return;
    const revalidateIfIdle = () => {
      if (
        document.visibilityState === "visible" &&
        current() &&
        !flight.current
      ) {
        void read().catch(() => {
          // Keep current view; transient focus refresh failures stay non-disruptive.
        });
      }
    };
    window.addEventListener("focus", revalidateIfIdle);
    document.addEventListener("visibilitychange", revalidateIfIdle);
    return () => {
      window.removeEventListener("focus", revalidateIfIdle);
      document.removeEventListener("visibilitychange", revalidateIfIdle);
    };
  }, [view?.reviewState, current, read]);

  // Lazily resolve previous review round's snapshot for direct "Changes since previous round" diff button.
  const prevRunId = view?.previousReviewRunId ?? null;
  useEffect(() => {
    setPreviousSnapshotId(null);
    if (!prevRunId || !owner.server || !owner.account) return;
    let active = true;
    void owner.server
      .gql({
        query: documentReviewQuery,
        variables: { workspaceId: owner.workspace.id, runId: prevRunId },
      })
      .then((response) => {
        if (!active || !current()) return;
        if (
          response.currentUser?.id !== owner.account?.id ||
          response.workspace?.id !== owner.workspace.id
        ) {
          return;
        }
        const prev = response.workspace.documentReview;
        if (prev?.reviewSnapshotId) {
          setPreviousSnapshotId(prev.reviewSnapshotId);
        }
      })
      .catch(() => {
        // Optional helper: never blocks formal review decision if previous round is gone.
      });
    return () => {
      active = false;
    };
  }, [prevRunId, owner.server, owner.account, owner.workspace.id, current]);

  // Lazily resolve the server-localized document status label for transitioned outcomes
  // without hardcoding preset status keys in client runtime code.
  const transitionedStatusKey =
    view?.automationOutcomes?.decisionStatusOutcome ===
    DocumentReviewStatusTransitionOutcome.Transitioned
      ? view.automationOutcomes.decisionStatusKey
      : view?.reviewState === DocumentReviewLifecycleState.Pending &&
          view.automationOutcomes?.startStatusOutcome ===
            DocumentReviewStatusTransitionOutcome.Transitioned
        ? view.automationOutcomes.startStatusKey
        : null;
  const sourceExternalId = view?.acceptedPlan.sourceExternalId ?? null;
  const sourceAvailable = view?.sourceAvailable ?? false;

  useEffect(() => {
    setLiveStatusLabel(null);
    if (
      !transitionedStatusKey ||
      !sourceExternalId ||
      !sourceAvailable ||
      !owner.server
    ) {
      return;
    }
    let active = true;
    void owner.server
      .gql({
        query: documentMetadataQuery,
        variables: {
          workspaceId: owner.workspace.id,
          docId: sourceExternalId,
        },
      })
      .then((response) => {
        if (!active || !current()) return;
        if (response.documentMetadata?.workspaceId !== owner.workspace.id) {
          return;
        }
        const statusRef = response.documentMetadata?.fields.find(
          (field) => field.key === "status",
        )?.reference;
        if (
          statusRef?.key === transitionedStatusKey &&
          statusRef.label?.trim()
        ) {
          setLiveStatusLabel({
            key: statusRef.key,
            label: statusRef.label.trim(),
          });
        }
      })
      .catch(() => {
        // Fallback label ("Document status updated") remains clean if metadata read fails.
      });
    return () => {
      active = false;
    };
  }, [
    transitionedStatusKey,
    sourceExternalId,
    sourceAvailable,
    owner.server,
    owner.workspace.id,
    current,
  ]);

  // Focus formal decision controls when redirected from the accidental-completion guard modal.
  useEffect(() => {
    if (
      !focusDecisionRequest ||
      consumedFocusRequest.current === focusDecisionRequest ||
      !view
    ) {
      return;
    }
    consumedFocusRequest.current = focusDecisionRequest;
    rootRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
    requestAnimationFrame(() => {
      if (!current()) return;
      (approveButtonRef.current ?? rootRef.current)?.focus();
      onDecisionFocused?.(focusDecisionRequest);
    });
  }, [focusDecisionRequest, view, current, onDecisionFocused]);

  const run = async (action: () => Promise<unknown>) => {
    if (flight.current || !current()) return;
    returnFocus.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    flight.current = true;
    setBusy(true);
    setFailed(false);
    try {
      await action();
    } catch (error) {
      if (current()) {
        if (["forbidden", "missing"].includes(classifyDatabaseError(error))) {
          setView(undefined);
          onReviewLoadedRef.current?.(null);
        }
        setFailed(true);
      }
    } finally {
      flight.current = false;
      if (current()) {
        setBusy(false);
        setSubmittingKind(null);
        if (pendingRevisionReload.current) {
          pendingRevisionReload.current = false;
          void loadRef.current().catch(() => {
            if (current()) setFailed(true);
          });
        }
      }
    }
  };

  useEffect(() => {
    if (!busy && current() && returnFocus.current) {
      const opener = returnFocus.current;
      returnFocus.current = null;
      if (opener.isConnected) opener.focus();
    }
  }, [busy, current]);

  useEffect(() => {
    if (busy || !current()) return;
    if (decisionMode === "request-changes") reasonRef.current?.focus();
    else if (decisionMode === "approve-note") approvalNoteRef.current?.focus();
  }, [decisionMode, busy, current]);

  const send = async (input: DecideDocumentReviewInput) => {
    await saveConfirmedAssistantAttempt(state, key, input, validateDecision);
    if (!current()) return;
    setAttempt(input);
    setEditing(false);
    const response = await owner.server!.gql({
      query: decideDocumentReviewMutation,
      variables: { input },
    });
    if (!current()) return;
    ++sequence.current;
    accept(response.decideDocumentReview, input.runId);
    if (response.decideDocumentReview.decision !== input.decision) {
      throw new Error("Review decision not confirmed");
    }
    await saveConfirmedAssistantAttempt(
      state,
      key,
      undefined,
      validateDecision,
    );
    if (current()) {
      setAttempt(undefined);
      setApprovalNote("");
      setReason("");
      setDecisionMode("idle");
      notifyDocumentReviewsChanged(
        owner.workspace.id,
        response.decideDocumentReview.acceptedPlan.sourceExternalId,
      );
      await onChanged();
    }
  };

  const approvalNoteTooLong =
    utf8ByteLength(approvalNote.trim()) > APPROVAL_NOTE_MAX_BYTES;
  const changeReasonTooLong =
    utf8ByteLength(reason.trim()) > CHANGE_REASON_MAX_BYTES;

  const decide = (kind: DocumentReviewDecisionKind) => {
    if (flight.current || !current() || !storageReady || (attempt && !editing))
      return;
    if (kind === DocumentReviewDecisionKind.RequestChanges) {
      if (!reason.trim()) {
        setRequired(true);
        reasonRef.current?.focus();
        return;
      }
      if (changeReasonTooLong) {
        reasonRef.current?.focus();
        return;
      }
    }
    if (kind === DocumentReviewDecisionKind.Approve && approvalNoteTooLong) {
      approvalNoteRef.current?.focus();
      return;
    }
    const chosenReason = reason.trim();
    const chosenApprovalNote =
      decisionMode === "approve-note" || editing ? approvalNote.trim() : "";
    setSubmittingKind(kind);
    void run(async () => {
      const latest = await read();
      if (
        !current() ||
        !latest ||
        (attempt && latest.run.id !== attempt.runId) ||
        latest.decision != null ||
        !(kind === DocumentReviewDecisionKind.Approve
          ? latest.canApprove
          : latest.canRequestChanges) ||
        latest.currentSourceRevision == null ||
        latest.expectedTaskEditRevision == null ||
        latest.expectedStatusEditRevision == null
      ) {
        return;
      }
      await send({
        runId: latest.run.id,
        waitId: latest.waitId,
        // An explicit correction keeps the reserved identity; late acceptance wins.
        requestId: attempt?.requestId ?? createOperationUuid(),
        expectedDocumentRevision: latest.currentSourceRevision,
        expectedTaskEditRevision: latest.expectedTaskEditRevision,
        expectedStatusEditRevision: latest.expectedStatusEditRevision,
        decision: kind,
        reason:
          kind === DocumentReviewDecisionKind.RequestChanges
            ? chosenReason
            : null,
        note:
          kind === DocumentReviewDecisionKind.Approve && chosenApprovalNote
            ? chosenApprovalNote
            : null,
      });
    });
  };

  const handleStopWithConfirmation = () => {
    if (!view?.canStop || busy || flight.current || !storageReady) return;
    openDatabaseDialogAfterMenuClose(() => {
      if (!current() || flight.current) return;
      stopConfirmOpenRef.current = true;
      openConfirmModal({
        title: t["com.myoxus.database.review.decision.stop-confirm-title"](),
        description:
          t["com.myoxus.database.review.decision.stop-confirm-description"](),
        confirmText: t["com.myoxus.database.review.decision.stop-action"](),
        cancelText: t.Cancel(),
        danger: true,
        returnFocus: false,
        onOpenChange: (open) => {
          if (!open) stopConfirmOpenRef.current = false;
        },
        onExitTransitionEnd: () => {
          stopConfirmOpenRef.current = false;
          const active =
            typeof document !== "undefined" ? document.activeElement : null;
          if (
            actionsTriggerRef.current?.isConnected &&
            (!active || active === document.body)
          ) {
            actionsTriggerRef.current.focus();
          }
        },
        onConfirm: async () => {
          stopConfirmOpenRef.current = false;
          await run(async () => {
            const latest = await read();
            if (!current() || !latest?.canStop) return;
            const response = await owner.server!.gql({
              query: stopDocumentReviewMutation,
              variables: { input: { runId: latest.run.id } },
            });
            if (current()) {
              ++sequence.current;
              accept(response.stopDocumentReview, latest.run.id);
              await saveConfirmedAssistantAttempt(
                state,
                key,
                undefined,
                validateDecision,
              );
              if (current()) {
                setAttempt(undefined);
                notifyDocumentReviewsChanged(
                  owner.workspace.id,
                  response.stopDocumentReview.acceptedPlan.sourceExternalId,
                );
                await onChanged();
              }
            }
          });
        },
      });
    });
  };

  const handleOpenResubmit = () => {
    if (!view || !current()) return;
    if (onRequestResubmit) {
      onRequestResubmit(view);
      return;
    }
    if (presentation?.open) {
      presentation.onClose();
    }
    setResubmitOpen(true);
  };

  const handleOpenDoc = () => {
    if (!view || !current() || !view.sourceAvailable) return;
    if (onOpenDoc) onOpenDoc(view.acceptedPlan.sourceExternalId);
    else workbench?.openDoc(view.acceptedPlan.sourceExternalId, { at: "tail" });
  };

  const handleOpenHistory = (
    selection: { snapshotId: string; versionId?: string | null },
    mode: "preview" | "changes",
  ) => {
    if (!view || !current() || !view.sourceAvailable) return;
    if (onOpenHistory) {
      onOpenHistory(selection, mode);
      return;
    }
    openDocumentReviewHistory(workbench, view.acceptedPlan.sourceExternalId, {
      ...selection,
      mode,
    });
  };

  const handleOpenTask = (targetRowId: string) => {
    if (!view || !current()) return;
    if (onOpenTask) {
      onOpenTask(view.acceptedPlan.destinationDatabaseId, targetRowId);
      return;
    }
    workbench?.open(
      `/tasks?${new URLSearchParams({
        databaseId: view.acceptedPlan.destinationDatabaseId,
        rowId: targetRowId,
      })}`,
      { at: "tail" },
    );
  };

  const onAvailable = presentation?.onAvailable;
  useEffect(() => {
    onAvailable?.(valid.current && (Boolean(view) || failed));
  }, [onAvailable, view, failed]);
  useEffect(() => () => onAvailable?.(false), [onAvailable]);

  const urgencyBadge = useMemo(() => {
    if (!view || view.reviewState !== DocumentReviewLifecycleState.Pending) {
      return null;
    }
    const deadlineMs = Date.parse(view.acceptedPlan.deadlineAt);
    if (!Number.isFinite(deadlineMs)) return null;
    const diffMs = deadlineMs - clockNowMs;
    if (diffMs <= 0) {
      return (
        <Badge
          fixed
          tone="error"
          data-testid="document-review-urgency-badge"
          data-urgency="overdue"
        >
          {t["com.myoxus.database.review.decision.overdue"]()}
        </Badge>
      );
    }
    if (diffMs <= URGENT_DEADLINE_WINDOW_MS) {
      const relative = formatRelativeDeadline(
        view.acceptedPlan.deadlineAt,
        t.language,
        clockNowMs,
      );
      if (!relative) return null;
      return (
        <Badge
          fixed
          tone="warning"
          data-testid="document-review-urgency-badge"
          data-urgency="soon"
        >
          {t["com.myoxus.database.review.decision.due-soon"]({ relative })}
        </Badge>
      );
    }
    return null;
  }, [view, clockNowMs, t]);

  const renderContent = () => {
    if (!valid.current) {
      return (
        <Notice tone="warning">
          {t["com.myoxus.database.setup.status.unavailable"]()}
        </Notice>
      );
    }
    if (view === null && !failed) return null;
    if (!view) {
      return failed ? (
        <Notice
          tone="warning"
          title={t["com.myoxus.database.setup.status.unavailable"]()}
        >
          <Button
            size="sm"
            variant="secondary"
            disabled={busy}
            onClick={() => void run(load)}
          >
            {t.Retry()}
          </Button>
        </Notice>
      ) : variant === "card" ? null : (
        <Group justify="center" py="md">
          <Loading />
        </Group>
      );
    }

    const isReviewTask = Boolean(rowId && view.reviewTaskId === rowId);
    const isFollowUpTask = Boolean(rowId && view.followUpTaskId === rowId);
    const isRevisionFollowUp =
      isFollowUpTask &&
      view.decision === DocumentReviewDecisionKind.RequestChanges;
    const isInvalidatedOrExpired =
      view.reviewState === DocumentReviewLifecycleState.Invalidated ||
      view.reviewState === DocumentReviewLifecycleState.Expired;
    const candidateReasonCode = isInvalidatedOrExpired
      ? (view.reasonCode ??
        (view.reviewState === DocumentReviewLifecycleState.Expired
          ? "DOCUMENT_REVIEW_EXPIRED"
          : view.sourceChangedSinceStart
            ? "DOCUMENT_REVIEW_SOURCE_CHANGED"
            : null))
      : null;
    const effectiveReasonCode =
      candidateReasonCode &&
      RECOGNIZED_REVIEW_REASON_CODES.has(candidateReasonCode)
        ? candidateReasonCode
        : null;
    const reasonCopy = effectiveReasonCode
      ? documentReviewReasonCopy(t, effectiveReasonCode)
      : null;

    const relativeDeadline =
      view.reviewState === DocumentReviewLifecycleState.Pending
        ? formatRelativeDeadline(
            view.acceptedPlan.deadlineAt,
            t.language,
            clockNowMs,
          )
        : null;

    const canRequestAgain = Boolean(
      view.sourceAvailable && (guardService ? Boolean(canCreate) : true),
    );
    const showDecisionControls =
      (view.canApprove || view.canRequestChanges) && (!attempt || editing);

    const outcomes = view.automationOutcomes;
    const hasTransitionOutcome =
      outcomes?.decisionStatusOutcome ===
        DocumentReviewStatusTransitionOutcome.Transitioned ||
      (view.reviewState === DocumentReviewLifecycleState.Pending &&
        outcomes?.startStatusOutcome ===
          DocumentReviewStatusTransitionOutcome.Transitioned);
    const statusOutcomeLabel =
      hasTransitionOutcome &&
      transitionedStatusKey &&
      liveStatusLabel?.key === transitionedStatusKey
        ? t["com.myoxus.database.review.decision.outcome-status"]({
            status: liveStatusLabel.label,
          })
        : hasTransitionOutcome
          ? t["com.myoxus.database.review.decision.outcome-status-updated"]()
          : null;

    const renewedDateLabel = outcomes?.renewedReviewDueAt
      ? formatDateTime(outcomes.renewedReviewDueAt, t.language, {
          ...regional,
          timezone: view.acceptedPlan.deadlineTimeZone,
        })
      : null;

    const pendingAutomationPills: string[] = [];
    if (view.reviewState === DocumentReviewLifecycleState.Pending) {
      if (view.autoTransitionStatus) {
        pendingAutomationPills.push(
          t["com.myoxus.database.review.request.options.pill-status"](),
        );
      }
      if (view.autoVersionOnApproval) {
        pendingAutomationPills.push(
          t["com.myoxus.database.review.request.options.pill-version"](),
        );
      }
      if (view.createHandoverTask) {
        pendingAutomationPills.push(
          t["com.myoxus.database.review.request.options.pill-handover"](),
        );
      }
    }

    const showFollowUpLink =
      view.followUpTaskAvailable && !isFollowUpTask && view.followUpTaskId;
    const showReviewLink =
      view.reviewTaskAvailable && !isReviewTask && view.reviewTaskId;
    const hasOutcomeContent = Boolean(
      statusOutcomeLabel ||
      (view.approvedVersionLabel && view.approvedVersionHistoryId) ||
      renewedDateLabel ||
      outcomes?.handoverTaskSkipped ||
      outcomes?.validUntilPrecedesNextReview ||
      showFollowUpLink ||
      showReviewLink ||
      pendingAutomationPills.length > 0,
    );

    const showRecoveryFooter = Boolean(
      (attempt && !editing) || (view.canRetry && !attempt) || failed,
    );

    const resolvedDocTitle =
      view.documentTitle?.trim() || view.acceptedPlan.title;

    const inner = (
      <Stack
        ref={rootRef}
        tabIndex={-1}
        gap="sm"
        data-testid="document-review-task"
        data-review-state={view.reviewState}
      >
        <Group
          justify="space-between"
          align="flex-start"
          gap="xs"
          wrap="nowrap"
        >
          <Group gap="xs" align="center" wrap="wrap" flex={1} miw={0}>
            <FileClockIcon aria-hidden style={{ flex: "0 0 auto" }} />
            <MyoxusText typographySlot="card-title">
              {t["com.myoxus.database.review.details"]()}
            </MyoxusText>
            <Badge
              fixed
              tone={documentReviewStateTone(view.reviewState)}
              data-testid="document-review-state-badge"
            >
              {documentReviewStateLabel(t, view.reviewState)}
            </Badge>
            {urgencyBadge}
          </Group>
          {view.canStop ? (
            <Menu
              contentOptions={{ align: "end" }}
              items={
                <MenuPanel data-testid="document-review-actions-menu">
                  <MenuItem
                    type="danger"
                    prefixIcon={<BanIcon />}
                    disabled={busy || !storageReady}
                    data-testid="document-review-stop-action"
                    onSelect={handleStopWithConfirmation}
                  >
                    {t["com.myoxus.database.review.decision.stop-action"]()}
                  </MenuItem>
                </MenuPanel>
              }
            >
              <IconButton
                ref={actionsTriggerRef}
                aria-label={t["com.myoxus.database.review.decision.actions"]()}
                data-testid="document-review-actions-trigger"
                disabled={busy}
              >
                <MoreHorizontalIcon />
              </IconButton>
            </Menu>
          ) : null}
        </Group>

        {failed ? (
          <Notice tone="warning" data-testid="document-review-error-notice">
            {attempt && !view.decision
              ? t["com.myoxus.database.setup.status.unknown"]()
              : t["com.myoxus.common.operation-failed"]()}
          </Notice>
        ) : null}

        {reasonCopy && effectiveReasonCode ? (
          <Notice
            tone="warning"
            title={reasonCopy.title}
            data-testid="document-review-reason-notice"
            data-reason-code={effectiveReasonCode}
          >
            <Stack gap="xs">
              {reasonCopy.description ? (
                <MyoxusText typographySlot="body-small">
                  {reasonCopy.description}
                </MyoxusText>
              ) : null}
              <Group gap="xs" wrap="wrap">
                {effectiveReasonCode === "DOCUMENT_REVIEW_SOURCE_CHANGED" &&
                view.reviewSnapshotId &&
                view.sourceAvailable ? (
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    prefix={<HistoryIcon />}
                    data-testid="document-review-view-changes"
                    onClick={() =>
                      handleOpenHistory(
                        { snapshotId: view.reviewSnapshotId! },
                        "changes",
                      )
                    }
                  >
                    {t["com.myoxus.database.review.decision.view-changes"]()}
                  </Button>
                ) : null}
                {canRequestAgain &&
                RECOVERABLE_REVIEW_REASON_CODES.has(effectiveReasonCode) ? (
                  <Button
                    ref={resubmitTriggerRef}
                    type="button"
                    variant="primary"
                    size="sm"
                    prefix={<RefreshCwIcon />}
                    data-testid={
                      effectiveReasonCode === "DOCUMENT_REVIEW_SOURCE_CHANGED"
                        ? "document-review-restart"
                        : "document-review-request-new"
                    }
                    onClick={handleOpenResubmit}
                  >
                    {effectiveReasonCode === "DOCUMENT_REVIEW_SOURCE_CHANGED"
                      ? t[
                          "com.myoxus.database.review.decision.restart-review"
                        ]()
                      : t["com.myoxus.database.review.decision.request-new"]()}
                  </Button>
                ) : null}
              </Group>
            </Stack>
          </Notice>
        ) : null}

        {isRevisionFollowUp ? (
          <Notice
            tone="warning"
            title={t[
              "com.myoxus.database.review.decision.revision-feedback-title"
            ]()}
            data-testid="document-review-revision-callout"
          >
            <Stack gap="xs">
              {view.reason ? (
                <MyoxusText typographySlot="body-small" preserveWhitespace>
                  {view.reason}
                </MyoxusText>
              ) : null}
              <Group gap="xs" wrap="wrap">
                {canRequestAgain ? (
                  <Button
                    ref={resubmitTriggerRef}
                    type="button"
                    variant="primary"
                    size="sm"
                    prefix={<RefreshCwIcon />}
                    data-testid="document-review-resubmit"
                    onClick={handleOpenResubmit}
                  >
                    {t["com.myoxus.database.review.decision.resubmit"]()}
                  </Button>
                ) : null}
                {showSource && view.sourceAvailable ? (
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    prefix={<ExternalLinkIcon />}
                    data-testid="document-review-revision-open-source"
                    onClick={handleOpenDoc}
                  >
                    {t["com.myoxus.database.review.open-source"]()}
                  </Button>
                ) : null}
              </Group>
            </Stack>
          </Notice>
        ) : view.decision ? (
          <Notice
            tone={
              view.decision === DocumentReviewDecisionKind.Approve
                ? "success"
                : "warning"
            }
            title={
              view.decision === DocumentReviewDecisionKind.Approve
                ? t["com.myoxus.database.review.decision.approved-title"]()
                : t[
                    "com.myoxus.database.review.decision.changes-requested-title"
                  ]()
            }
            data-testid="document-review-decision-outcome"
          >
            <Stack gap="xs">
              {view.decidedAt ? (
                <MyoxusText typographySlot="caption" tone="secondary">
                  {t["com.myoxus.database.review.decision.decided-at"]({
                    date: formatDateTime(view.decidedAt, t.language, regional),
                  })}
                </MyoxusText>
              ) : null}
              {view.decision === DocumentReviewDecisionKind.Approve &&
              view.approvalNote ? (
                <MyoxusText typographySlot="body-small" preserveWhitespace>
                  {view.approvalNote}
                </MyoxusText>
              ) : null}
              {view.decision === DocumentReviewDecisionKind.RequestChanges &&
              view.reason ? (
                <MyoxusText typographySlot="body-small" preserveWhitespace>
                  {view.reason}
                </MyoxusText>
              ) : null}
              {view.decision === DocumentReviewDecisionKind.RequestChanges &&
              canRequestAgain &&
              view.requesterId === owner.account?.id ? (
                <Group gap="xs" wrap="wrap">
                  <Button
                    ref={resubmitTriggerRef}
                    type="button"
                    variant="primary"
                    size="sm"
                    prefix={<RefreshCwIcon />}
                    data-testid="document-review-resubmit"
                    onClick={handleOpenResubmit}
                  >
                    {t["com.myoxus.database.review.decision.resubmit"]()}
                  </Button>
                </Group>
              ) : null}
            </Stack>
          </Notice>
        ) : null}

        <DataList
          orientation="horizontal"
          size="sm"
          labelWidth={0}
          styles={REVIEW_DATA_LIST_STYLES}
          data-testid="document-review-metadata"
        >
          {showSource ? (
            <DataList.Item>
              <DataList.ItemLabel>
                {t["com.myoxus.common.kind.document"]()}
              </DataList.ItemLabel>
              <DataList.ItemValue>
                {view.sourceAvailable ? (
                  <Group gap="2xs" align="flex-start" wrap="nowrap">
                    <FileTextIcon
                      aria-hidden
                      style={{ flex: "0 0 auto", marginTop: "0.15em" }}
                    />
                    <InlineActionButton
                      onClick={handleOpenDoc}
                      data-testid="document-review-document-link"
                      title={resolvedDocTitle}
                      style={{
                        minWidth: 0,
                        textAlign: "left",
                        overflowWrap: "break-word",
                      }}
                    >
                      {resolvedDocTitle}
                    </InlineActionButton>
                  </Group>
                ) : (
                  <Group gap="2xs" align="flex-start" wrap="nowrap">
                    <FileTextIcon
                      aria-hidden
                      style={{ flex: "0 0 auto", marginTop: "0.15em" }}
                    />
                    <MyoxusText
                      typographySlot="body-small"
                      tone="secondary"
                      lineClamp={2}
                      title={resolvedDocTitle}
                      data-testid="document-review-document-link"
                      style={{ minWidth: 0 }}
                    >
                      {resolvedDocTitle}
                    </MyoxusText>
                  </Group>
                )}
              </DataList.ItemValue>
            </DataList.Item>
          ) : null}
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.database.review.decision.requester"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              <InlineMemberList members={[view.requesterId]} />
            </DataList.ItemValue>
          </DataList.Item>
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.database.review.request.reviewer"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              <InlineMemberList members={[view.reviewerId]} />
            </DataList.ItemValue>
          </DataList.Item>
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.database.review.request.deadline"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              <Stack gap="2xs">
                <MyoxusText typographySlot="body-small">
                  {deadlineLabel(view.acceptedPlan, t.language, regional)}
                </MyoxusText>
                {relativeDeadline ? (
                  <MyoxusText typographySlot="caption" tone="secondary">
                    {relativeDeadline}
                  </MyoxusText>
                ) : null}
              </Stack>
            </DataList.ItemValue>
          </DataList.Item>
          {view.note ? (
            <DataList.Item>
              <DataList.ItemLabel>
                {t["com.myoxus.database.review.request.note"]()}
              </DataList.ItemLabel>
              <DataList.ItemValue>
                <MyoxusText typographySlot="body-small" preserveWhitespace>
                  {view.note}
                </MyoxusText>
              </DataList.ItemValue>
            </DataList.Item>
          ) : null}
          {hasOutcomeContent ? (
            <DataList.Item>
              <DataList.ItemLabel>
                {view.decision
                  ? t["com.myoxus.database.review.decision.outcomes"]()
                  : t[
                      "com.myoxus.database.review.request.summary.automations"
                    ]()}
              </DataList.ItemLabel>
              <DataList.ItemValue>
                <Stack gap="xs">
                  <Group gap="xs" wrap="wrap" align="center">
                    {statusOutcomeLabel ? (
                      <Badge
                        fixed
                        tone={
                          view.decision === DocumentReviewDecisionKind.Approve
                            ? "success"
                            : "info"
                        }
                        data-testid="document-review-outcome-status"
                      >
                        {statusOutcomeLabel}
                      </Badge>
                    ) : null}
                    {view.approvedVersionLabel &&
                    view.approvedVersionHistoryId ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        prefix={<HistoryIcon />}
                        disabled={!view.sourceAvailable}
                        data-testid="document-review-open-version"
                        onClick={() =>
                          handleOpenHistory(
                            {
                              snapshotId: view.approvedVersionHistoryId!,
                              versionId: view.approvedVersionId,
                            },
                            "preview",
                          )
                        }
                      >
                        {t["com.myoxus.database.review.decision.open-version"]({
                          version: view.approvedVersionLabel,
                        })}
                      </Button>
                    ) : null}
                    {renewedDateLabel ? (
                      <Badge
                        fixed
                        tone="info"
                        data-testid="document-review-outcome-renewed"
                      >
                        {t[
                          "com.myoxus.database.review.decision.outcome-renewed"
                        ]({
                          date: renewedDateLabel,
                        })}
                      </Badge>
                    ) : null}
                    {pendingAutomationPills.map((pill) => (
                      <Badge key={pill} fixed tone="neutral">
                        {pill}
                      </Badge>
                    ))}
                    {showFollowUpLink ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        prefix={<ExternalLinkIcon />}
                        data-testid="document-review-open-follow-up"
                        onClick={() => handleOpenTask(view.followUpTaskId)}
                      >
                        {t["com.myoxus.database.review.open-follow-up"]()}
                      </Button>
                    ) : null}
                    {showReviewLink ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        prefix={<ExternalLinkIcon />}
                        data-testid="document-review-open-review-task"
                        onClick={() => handleOpenTask(view.reviewTaskId)}
                      >
                        {t["com.myoxus.database.review.open-task"]()}
                      </Button>
                    ) : null}
                  </Group>
                  {outcomes?.handoverTaskSkipped ? (
                    <MyoxusText typographySlot="caption" tone="secondary">
                      {t[
                        "com.myoxus.database.review.decision.outcome-handover-skipped"
                      ]()}
                    </MyoxusText>
                  ) : null}
                  {outcomes?.validUntilPrecedesNextReview ? (
                    <MyoxusText typographySlot="caption" tone="warning">
                      {t[
                        "com.myoxus.database.review.decision.outcome-valid-until-warning"
                      ]()}
                    </MyoxusText>
                  ) : null}
                </Stack>
              </DataList.ItemValue>
            </DataList.Item>
          ) : null}
        </DataList>

        {showDecisionControls ? (
          <>
            <Divider />
            <Stack gap="sm" data-testid="document-review-decision-panel">
              {previousSnapshotId && view.sourceAvailable ? (
                <Group justify="flex-start">
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    prefix={<HistoryIcon />}
                    data-testid="document-review-diff-previous"
                    onClick={() =>
                      handleOpenHistory(
                        { snapshotId: previousSnapshotId },
                        "changes",
                      )
                    }
                  >
                    {t[
                      "com.myoxus.database.review.decision.diff-since-previous"
                    ]()}
                  </Button>
                </Group>
              ) : null}

              {decisionMode === "idle" ? (
                <Stack gap="xs">
                  <Group gap="xs" wrap="wrap">
                    <Button
                      ref={approveButtonRef}
                      type="button"
                      variant="primary"
                      size="sm"
                      prefix={<CheckCircle2Icon />}
                      loading={
                        busy &&
                        submittingKind === DocumentReviewDecisionKind.Approve
                      }
                      disabled={busy || !storageReady || !view.canApprove}
                      data-testid="document-review-approve-button"
                      onClick={() => decide(DocumentReviewDecisionKind.Approve)}
                    >
                      {t["com.myoxus.database.review.approve"]()}
                    </Button>
                    <Button
                      type="button"
                      variant="secondary"
                      size="sm"
                      prefix={<EditIcon />}
                      disabled={
                        busy || !storageReady || !view.canRequestChanges
                      }
                      data-testid="document-review-request-changes-toggle"
                      onClick={() => {
                        setDecisionMode("request-changes");
                        setRequired(false);
                      }}
                    >
                      {t["com.myoxus.database.review.request-changes"]()}
                    </Button>
                  </Group>
                  {view.canApprove ? (
                    <Group justify="flex-start">
                      <Button
                        type="button"
                        variant="plain"
                        size="sm"
                        prefix={<MessageSquareTextIcon />}
                        disabled={busy || !storageReady}
                        data-testid="document-review-add-approval-note"
                        onClick={() => setDecisionMode("approve-note")}
                      >
                        {t[
                          "com.myoxus.database.review.decision.add-approval-note"
                        ]()}
                      </Button>
                    </Group>
                  ) : null}
                </Stack>
              ) : decisionMode === "approve-note" ? (
                <Stack gap="xs">
                  <Textarea
                    ref={approvalNoteRef}
                    label={t[
                      "com.myoxus.database.review.decision.approval-note-label"
                    ]()}
                    placeholder={t[
                      "com.myoxus.database.review.decision.approval-note-placeholder"
                    ]()}
                    value={approvalNote}
                    onChange={setApprovalNote}
                    disabled={busy}
                    autosize
                    minRows={2}
                    maxRows={5}
                    error={
                      approvalNoteTooLong
                        ? t[
                            "com.myoxus.database.review.request.note-too-long"
                          ]()
                        : undefined
                    }
                    data-testid="document-review-approval-note-input"
                  />
                  <Group gap="xs" wrap="wrap">
                    <Button
                      type="button"
                      variant="primary"
                      size="sm"
                      prefix={<CheckCircle2Icon />}
                      loading={
                        busy &&
                        submittingKind === DocumentReviewDecisionKind.Approve
                      }
                      disabled={
                        busy ||
                        !storageReady ||
                        !view.canApprove ||
                        approvalNoteTooLong
                      }
                      data-testid="document-review-approve-submit"
                      onClick={() => decide(DocumentReviewDecisionKind.Approve)}
                    >
                      {t["com.myoxus.database.review.approve"]()}
                    </Button>
                    <Button
                      type="button"
                      variant="secondary"
                      size="sm"
                      disabled={busy}
                      data-testid="document-review-decision-cancel"
                      onClick={() => {
                        setDecisionMode("idle");
                        if (editing) setEditing(false);
                      }}
                    >
                      {t.Cancel()}
                    </Button>
                  </Group>
                </Stack>
              ) : (
                <Stack gap="xs">
                  <Textarea
                    ref={reasonRef}
                    label={t["com.myoxus.database.review.reason"]()}
                    placeholder={t[
                      "com.myoxus.database.review.decision.reason-placeholder"
                    ]()}
                    value={reason}
                    onChange={(value) => {
                      setReason(value);
                      setRequired(false);
                    }}
                    disabled={busy}
                    autosize
                    minRows={3}
                    maxRows={6}
                    error={
                      required
                        ? t["com.myoxus.page-properties.property.required"]()
                        : changeReasonTooLong
                          ? t[
                              "com.myoxus.database.review.request.note-too-long"
                            ]()
                          : undefined
                    }
                    data-testid="document-review-reason-input"
                  />
                  <Group gap="xs" wrap="wrap">
                    <Button
                      type="button"
                      variant="primary"
                      size="sm"
                      prefix={<AlertTriangleIcon />}
                      loading={
                        busy &&
                        submittingKind ===
                          DocumentReviewDecisionKind.RequestChanges
                      }
                      disabled={
                        busy ||
                        !storageReady ||
                        !view.canRequestChanges ||
                        changeReasonTooLong
                      }
                      data-testid="document-review-request-changes-submit"
                      onClick={() =>
                        decide(DocumentReviewDecisionKind.RequestChanges)
                      }
                    >
                      {t[
                        "com.myoxus.database.review.decision.submit-changes"
                      ]()}
                    </Button>
                    <Button
                      type="button"
                      variant="secondary"
                      size="sm"
                      disabled={busy}
                      data-testid="document-review-decision-cancel"
                      onClick={() => {
                        setDecisionMode("idle");
                        setRequired(false);
                        if (editing) setEditing(false);
                      }}
                    >
                      {t.Cancel()}
                    </Button>
                  </Group>
                </Stack>
              )}
            </Stack>
          </>
        ) : null}

        {showRecoveryFooter ? (
          <Group gap="xs" wrap="wrap">
            {attempt && !editing ? (
              <Button
                type="button"
                variant="secondary"
                size="sm"
                data-testid="document-review-retry"
                disabled={
                  busy ||
                  !storageReady ||
                  (!view.decision &&
                    !view.canRetry &&
                    !(attempt.decision === DocumentReviewDecisionKind.Approve
                      ? view.canApprove
                      : view.canRequestChanges))
                }
                onClick={() =>
                  void run(async () => {
                    const latest = await read();
                    if (!current() || !latest) return;
                    if (latest.run.id !== attempt.runId) {
                      throw new Error("Review changed");
                    }
                    if (
                      latest.decision != null ||
                      latest.reviewState !==
                        DocumentReviewLifecycleState.Pending
                    ) {
                      await saveConfirmedAssistantAttempt(
                        state,
                        key,
                        undefined,
                        validateDecision,
                      );
                      if (current()) setAttempt(undefined);
                      return;
                    }
                    if (latest.canRetry) {
                      const response = await owner.server!.gql({
                        query: retryDocumentReviewMutation,
                        variables: { input: { runId: latest.run.id } },
                      });
                      if (current()) {
                        ++sequence.current;
                        accept(response.retryDocumentReview, latest.run.id);
                        notifyDocumentReviewsChanged(
                          owner.workspace.id,
                          response.retryDocumentReview.acceptedPlan
                            .sourceExternalId,
                        );
                        await onChanged();
                      }
                      return;
                    }
                    if (
                      !(attempt.decision === DocumentReviewDecisionKind.Approve
                        ? latest.canApprove
                        : latest.canRequestChanges)
                    ) {
                      return;
                    }
                    await send(attempt);
                  })
                }
              >
                {t.Retry()}
              </Button>
            ) : view.canRetry ? (
              <Button
                type="button"
                variant="secondary"
                size="sm"
                data-testid="document-review-retry"
                disabled={busy || !storageReady}
                onClick={() =>
                  void run(async () => {
                    const latest = await read();
                    if (!current() || !latest?.canRetry) return;
                    const response = await owner.server!.gql({
                      query: retryDocumentReviewMutation,
                      variables: { input: { runId: latest.run.id } },
                    });
                    if (current()) {
                      ++sequence.current;
                      accept(response.retryDocumentReview, latest.run.id);
                      notifyDocumentReviewsChanged(
                        owner.workspace.id,
                        response.retryDocumentReview.acceptedPlan
                          .sourceExternalId,
                      );
                      await onChanged();
                    }
                  })
                }
              >
                {t.Retry()}
              </Button>
            ) : failed ? (
              <Button
                type="button"
                variant="secondary"
                size="sm"
                data-testid="document-review-retry"
                disabled={busy}
                onClick={() => void run(load)}
              >
                {t.Retry()}
              </Button>
            ) : null}

            {attempt &&
            !editing &&
            !view.decision &&
            (view.canApprove || view.canRequestChanges) ? (
              <Button
                type="button"
                variant="secondary"
                size="sm"
                disabled={busy || !storageReady}
                onClick={() =>
                  void run(async () => {
                    const latest = await read();
                    if (
                      !current() ||
                      !latest ||
                      latest.run.id !== attempt.runId ||
                      latest.decision != null ||
                      !(latest.canApprove || latest.canRequestChanges)
                    ) {
                      return;
                    }
                    if (
                      attempt.decision ===
                      DocumentReviewDecisionKind.RequestChanges
                    ) {
                      setReason(attempt.reason ?? "");
                      setDecisionMode("request-changes");
                    } else {
                      setApprovalNote(attempt.note ?? "");
                      setDecisionMode("approve-note");
                    }
                    setRequired(false);
                    setEditing(true);
                  })
                }
              >
                {t["com.myoxus.database.review.edit-unaccepted"]()}
              </Button>
            ) : null}
          </Group>
        ) : null}

        {!presentation && resubmitOpen ? (
          <DocumentReviewRequestModal
            open={resubmitOpen}
            onOpenChange={setResubmitOpen}
            target={
              databaseId && rowId ? { databaseId, taskId: rowId } : undefined
            }
            initialDocument={{
              id: view.acceptedPlan.sourceDocumentId,
              externalId: view.acceptedPlan.sourceExternalId,
              title: resolvedDocTitle,
            }}
            lockDocument
            initialReviewerId={view.reviewerId}
            initialDestinationDatabaseId={
              view.acceptedPlan.destinationDatabaseId
            }
            initialNote={view.note ?? null}
            initialAutoTransitionStatus={view.autoTransitionStatus}
            initialAutoVersionOnApproval={view.autoVersionOnApproval}
            initialCreateHandoverTask={view.createHandoverTask}
            previousReviewRunId={view.run.id}
            onOpenShare={onOpenShare}
            returnFocusRef={resubmitTriggerRef}
            onCreated={(created) => {
              onCreatedReview?.(created);
              void onChanged();
            }}
          />
        ) : null}
      </Stack>
    );

    if (variant === "card") {
      return (
        <Card padding="md" withBorder data-testid="document-review-task-card">
          {inner}
        </Card>
      );
    }
    return inner;
  };

  if (!presentation) return renderContent();
  return (
    <>
      <Modal
        open={presentation.open}
        title={t["com.myoxus.database.review.details"]()}
        width="lg"
        scrollable
        persistent={busy}
        onOpenChange={(open) => {
          if (!open && !flight.current) presentation.onClose();
        }}
        returnFocusRef={presentation.returnFocusRef}
      >
        {presentation.open ? renderContent() : null}
      </Modal>
      {resubmitOpen && view ? (
        <DocumentReviewRequestModal
          open={resubmitOpen}
          onOpenChange={setResubmitOpen}
          target={
            databaseId && rowId ? { databaseId, taskId: rowId } : undefined
          }
          initialDocument={{
            id: view.acceptedPlan.sourceDocumentId,
            externalId: view.acceptedPlan.sourceExternalId,
            title: view.documentTitle?.trim() || view.acceptedPlan.title,
          }}
          lockDocument
          initialReviewerId={view.reviewerId}
          initialDestinationDatabaseId={view.acceptedPlan.destinationDatabaseId}
          initialNote={view.note ?? null}
          initialAutoTransitionStatus={view.autoTransitionStatus}
          initialAutoVersionOnApproval={view.autoVersionOnApproval}
          initialCreateHandoverTask={view.createHandoverTask}
          previousReviewRunId={view.run.id}
          onOpenShare={onOpenShare}
          returnFocusRef={presentation.returnFocusRef}
          onCreated={(created) => {
            onCreatedReview?.(created);
            void onChanged();
          }}
        />
      ) : null}
    </>
  );
}
