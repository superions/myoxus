// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Focused 2-step document review request wizard (`DRV10-07`).
 *
 * Built exclusively on `@myoxus/ui-facade` primitives with live server
 * pre-flight checks (`documentReviewPreflight`), smart defaults, explicit
 * summary preview (`prepareDocumentReview`), and per-`requestId` durable
 * transport recovery (`startDocumentReview`) so concurrent reviews for
 * different documents never block one another.
 */
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { MemberSelectorInline } from "@myoxus/core/components/member-selector";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { GlobalState } from "@myoxus/core/modules/storage";
import { TEMPLATE_SUGGESTION_CLIENT_VERSION } from "@myoxus/core/modules/template-doc/services/template-doc";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import { UserFriendlyError } from "@myoxus/error";
import {
  AssistantContext,
  AssistantInputTarget,
  AssistantNativeActionKind,
  AssistantValueType,
  WorkspaceAutomationRunOrigin,
  documentMetadataQuery,
  documentReviewQuery,
  documentReviewRequestQuery,
  prepareDocumentReviewQuery,
  startDocumentReviewMutation,
  type AssistantPackageFragmentFragment,
  type DocumentReviewFragmentFragment,
  type DocumentReviewPreflightFragmentFragment,
  type PreparedDocumentReviewFragmentFragment,
  type StartDocumentReviewInput,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  AlertTriangleIcon,
  CheckCircleIcon,
  ExternalLinkIcon,
  FileClockIcon,
  FileIcon,
  FolderIcon,
  ShareIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  BadgeList,
  BadgeListItem,
  Button,
  Card,
  DataList,
  DialogFooterActions,
  Divider,
  FormRow,
  FormSelect,
  Group,
  InlineActionButton,
  Input,
  Loading,
  Modal,
  MyoxusText,
  Notice,
  SettingsSwitchRow,
  SimpleGrid,
  Stack,
  StatusDot,
  Stepper,
  StepperStep,
  Textarea,
  ThemeIcon,
  notify,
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
import { useAssistantPackage } from "../presentation/use-assistant-package";
import {
  assistantAnswerPayload,
  assistantValue,
  type AssistantAnswers,
} from "../presentation/values";
import {
  databaseWallTimeToInstant,
  databaseZonedDate,
  databaseZonedDateTime,
} from "../shared/schedule";
import {
  useTaskDestinations,
  useTaskIdentity,
  type TaskDestination,
} from "../tasks/use-workspace-tasks";
import {
  documentReviewStartAttemptKey,
  saveDocumentReviewStartAttempt,
  type DocumentReviewStartAttempt,
} from "./context-documents-attempt";
import {
  fetchDocumentReviewPreflight,
  notifyDocumentReviewsChanged,
} from "./document-review-client";

const DOCUMENT_REVIEW_NOTE_MAX_BYTES = 8192;
const DEADLINE_PRESET_DAYS = [3, 7, 14] as const;

const SUMMARY_DATA_LIST_STYLES = {
  root: {
    display: "grid",
    gridTemplateColumns: "fit-content(38%) minmax(0, 1fr)",
    columnGap: "var(--mantine-spacing-md)",
    rowGap: "var(--mantine-spacing-xs)",
    margin: 0,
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

export interface DocumentReviewInitialDocument {
  /** Server-internal UUID when known; resolved via `documentMetadata` when omitted. */
  id?: string | null;
  /** Workspace-local document key used by editor routes and organizer links. */
  externalId?: string | null;
  /** Fallback display title before live server pre-flight resolves. */
  title?: string | null;
}

export interface DocumentReviewRequestModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Optional pre-loaded `myoxus.assistant.document-review` package descriptor. */
  descriptor?: AssistantPackageFragmentFragment;
  /** Launching container target; falls back to Workspace Tasks when omitted. */
  target?: {
    databaseId: string;
    taskId?: string | null;
  };
  /** Pre-selected document (from document header, DocInfoDialog, or re-submit). */
  initialDocument?: DocumentReviewInitialDocument | null;
  /** Lock document selection when launched from an open document or 1-click re-submit. */
  lockDocument?: boolean;
  initialReviewerId?: string | null;
  initialDestinationDatabaseId?: string | null;
  initialNote?: string | null;
  initialAutoTransitionStatus?: boolean;
  initialAutoVersionOnApproval?: boolean;
  initialCreateHandoverTask?: boolean;
  previousReviewRunId?: string | null;
  /** Optional callback to open the document's Share dialog when launched inside a document. */
  onOpenShare?: (docExternalId: string) => void;
  /** Optional callback when the user clicks "Open active review" on the pre-flight notice. */
  onOpenActiveReview?: (runId: string) => void;
  /** Callback invoked immediately after the server confirms review creation. */
  onCreated?: (review: DocumentReviewFragmentFragment) => void;
  /** Optional exit transition hook for modal hosts coordinating sibling dialogs. */
  onExitTransitionEnd?: () => void;
  /** Whether closing the modal restores focus to the trigger. Set false during modal-to-modal handoffs. */
  returnFocus?: boolean;
  /** Durable focus target when opened from transient menus. */
  returnFocusRef?: RefObject<HTMLElement | null>;
}

type SelectedReviewDocument = {
  id: string | null;
  externalId: string | null;
  title: string;
};

type DeadlinePreset = "3" | "7" | "14" | "metadata" | "custom";
type DocUuidStatus = "idle" | "loading" | "ready" | "error";

function utf8ByteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

/** Normalize UI locale to one of the four server-admitted package locales. */
export function normalizeReviewLocale(
  language: string,
): "en" | "de" | "fr" | "es" {
  const base = language.split("-")[0]?.toLowerCase();
  if (base === "de" || base === "fr" || base === "es") return base;
  return "en";
}

/** Format a deadline relative to `nowMs` using `Intl.RelativeTimeFormat`. */
export function formatRelativeDeadline(
  iso: string,
  language: string,
  nowMs = Date.now(),
): string | null {
  const targetMs = Date.parse(iso);
  if (!Number.isFinite(targetMs)) return null;
  const diffSeconds = Math.round((targetMs - nowMs) / 1000);
  try {
    const rtf = new Intl.RelativeTimeFormat(language, { numeric: "auto" });
    const absSeconds = Math.abs(diffSeconds);
    if (absSeconds < 3600) {
      const minutes = Math.round(diffSeconds / 60);
      return rtf.format(
        minutes === 0 ? (diffSeconds >= 0 ? 1 : -1) : minutes,
        "minute",
      );
    }
    if (absSeconds < 86_400) {
      return rtf.format(Math.round(diffSeconds / 3600), "hour");
    }
    const days = Math.round(diffSeconds / 86_400);
    if (Math.abs(days) < 60) {
      return rtf.format(days, "day");
    }
    return rtf.format(Math.round(days / 30), "month");
  } catch {
    return null;
  }
}

/** Map server `MIX_REVIEW_*` and deterministic automation/database error codes. */
export function formatDocumentReviewError(
  t: ReturnType<typeof useI18n>,
  error: unknown,
): { code: string | null; message: string; deterministic: boolean } {
  const friendly = UserFriendlyError.fromAny(error);
  const extensionCode =
    typeof friendly.extensions?.code === "string"
      ? friendly.extensions.code
      : null;
  const rawCode =
    extensionCode ??
    (typeof friendly.code === "string" &&
    friendly.code !== "INTERNAL_SERVER_ERROR"
      ? friendly.code
      : null);
  switch (rawCode) {
    case "MIX_REVIEW_REVIEWER_NO_DOC_ACCESS":
      return {
        code: rawCode,
        message: t["com.myoxus.database.review.error.reviewer-no-doc-access"](),
        deterministic: true,
      };
    case "MIX_REVIEW_REVIEWER_CANNOT_DECIDE":
      return {
        code: rawCode,
        message: t["com.myoxus.database.review.error.reviewer-cannot-decide"](),
        deterministic: true,
      };
    case "MIX_REVIEW_DEADLINE_NOT_FUTURE":
      return {
        code: rawCode,
        message: t["com.myoxus.database.review.error.deadline-not-future"](),
        deterministic: true,
      };
    case "MIX_REVIEW_SOURCE_UNAVAILABLE":
      return {
        code: rawCode,
        message: t["com.myoxus.database.review.error.source-unavailable"](),
        deterministic: true,
      };
    case "MIX_REVIEW_TITLE_REQUIRED":
      return {
        code: rawCode,
        message: t["com.myoxus.database.review.error.title-required"](),
        deterministic: true,
      };
    case "MIX_AUTOMATION_ACTION_INVALID":
    case "MIX_AUTOMATION_FORBIDDEN":
    case "MIX_AUTOMATION_NOT_FOUND":
    case "MIX_AUTOMATION_RUN_NOT_RETRYABLE":
    case "MIX_AUTOMATION_IDEMPOTENCY_CONFLICT":
    case "MIX_AUTOMATION_RATE_LIMITED":
    case "MIX_DATABASE_QUERY_INVALID":
    case "MIX_DATABASE_FORBIDDEN":
    case "MIX_DATABASE_NOT_FOUND":
    case "FORBIDDEN":
    case "NOT_FOUND":
      return {
        code: rawCode,
        message: t["com.myoxus.common.operation-failed"](),
        deterministic: true,
      };
    default:
      return {
        code: rawCode,
        message: t["com.myoxus.common.operation-failed"](),
        deterministic: false,
      };
  }
}

function computePresetDeadlineInstant(
  days: number,
  timeZone: string,
  nowMs = Date.now(),
): string {
  const futureDate = new Date(nowMs + days * 86_400_000);
  const zonedDay = databaseZonedDate(futureDate.toISOString(), timeZone);
  const instant = databaseWallTimeToInstant(`${zonedDay} 17:00:00`, timeZone);
  if (instant && Date.parse(instant) > nowMs + 60_000) {
    return instant;
  }
  return futureDate.toISOString();
}

function resolveDestinationLabel(
  readyDestinations: readonly TaskDestination[],
  databaseId: string | null,
  t: ReturnType<typeof useI18n>,
  fallbackToUnavailable: boolean,
): string {
  const match = databaseId
    ? readyDestinations.find((item) => item.databaseId === databaseId)
    : undefined;
  if (match) {
    return match.workspaceTasks
      ? t["com.myoxus.database.tasks.workspace-tasks"]()
      : match.title;
  }
  return fallbackToUnavailable
    ? t["com.myoxus.database.row_detail.unavailable"]()
    : t["com.myoxus.database.tasks.workspace-tasks"]();
}

function isDocumentReviewDescriptor(
  descriptor: AssistantPackageFragmentFragment,
): boolean {
  return descriptor.components.some(
    (component) =>
      component.action.kind === AssistantNativeActionKind.RequestDocumentReview,
  );
}

function buildReviewAnswers(
  descriptor: AssistantPackageFragmentFragment,
  values: {
    documentId: string;
    reviewerId: string;
    destinationDatabaseId: string | null;
    title: string;
    deadlineAt: string;
    deadlineTimeZone: string;
    note: string;
    autoTransitionStatus: boolean;
    autoVersionOnApproval: boolean;
    createHandoverTask: boolean;
  },
): AssistantAnswers {
  const answers: Record<string, ReturnType<typeof assistantValue>> = {};
  for (const input of descriptor.inputs) {
    switch (input.target) {
      case AssistantInputTarget.SourceDocument:
        answers[input.id] = assistantValue(AssistantValueType.Document, {
          documentId: values.documentId,
        });
        break;
      case AssistantInputTarget.Reviewer:
      case AssistantInputTarget.Assignees:
        answers[input.id] = assistantValue(AssistantValueType.Members, {
          memberIds: [values.reviewerId],
        });
        break;
      case AssistantInputTarget.Destination:
        if (values.destinationDatabaseId) {
          answers[input.id] = assistantValue(
            AssistantValueType.DatabaseDestination,
            { databaseId: values.destinationDatabaseId },
          );
        }
        break;
      case AssistantInputTarget.Title:
        answers[input.id] = assistantValue(AssistantValueType.Text, {
          text: values.title.trim(),
        });
        break;
      case AssistantInputTarget.Deadline:
        answers[input.id] = assistantValue(AssistantValueType.DateTime, {
          dateTime: {
            start: values.deadlineAt,
            end: null,
            allDay: false,
            timeZone: values.deadlineTimeZone,
          },
        });
        break;
      case AssistantInputTarget.Description: {
        const trimmed = values.note.trim();
        if (trimmed) {
          answers[input.id] = assistantValue(AssistantValueType.Text, {
            text: trimmed,
          });
        }
        break;
      }
      case AssistantInputTarget.AutoTransitionStatus:
        answers[input.id] = assistantValue(AssistantValueType.Boolean, {
          boolean: values.autoTransitionStatus,
        });
        break;
      case AssistantInputTarget.AutoVersionOnApproval:
        answers[input.id] = assistantValue(AssistantValueType.Boolean, {
          boolean: values.autoVersionOnApproval,
        });
        break;
      case AssistantInputTarget.CreateHandoverTask:
        answers[input.id] = assistantValue(AssistantValueType.Boolean, {
          boolean: values.createHandoverTask,
        });
        break;
      default:
        break;
    }
  }
  return answers;
}

/**
 * Focused 2-step document review request wizard.
 *
 * Step 1 collects document, title, reviewer, deadline, optional note, and
 * automation options with live server pre-flight diagnostics. Step 2 presents
 * the server-prepared summary (`DataList` + Approve/Changes outcome cards)
 * before starting the formal review with per-`requestId` idempotency.
 */
export function DocumentReviewRequestModal({
  open,
  onOpenChange,
  onExitTransitionEnd,
  returnFocus,
  returnFocusRef,
  ...props
}: DocumentReviewRequestModalProps) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const [submitting, setSubmitting] = useState(false);

  const ownerReady = Boolean(
    owner.identity &&
    owner.server &&
    owner.account &&
    owner.availability.status === "available",
  );

  return (
    <Modal
      open={open}
      onOpenChange={(next) => {
        if (!next && submitting) return;
        onOpenChange(next);
      }}
      title={t["com.myoxus.database.review.request.title"]()}
      width="lg"
      scrollable
      persistent={submitting}
      onExitTransitionEnd={onExitTransitionEnd}
      returnFocus={returnFocus}
      returnFocusRef={returnFocusRef}
      contentOptions={{ "data-testid": "document-review-request-modal" }}
    >
      {open ? (
        ownerReady ? (
          <DocumentReviewRequestModalBody
            key={JSON.stringify([
              owner.identity,
              props.initialDocument?.id ?? null,
              props.initialDocument?.externalId ?? null,
              props.previousReviewRunId ?? null,
            ])}
            {...props}
            onClose={() => onOpenChange(false)}
            onSubmittingChange={setSubmitting}
          />
        ) : (
          <Notice tone="warning">
            {t["com.myoxus.database.setup.status.unavailable"]()}
          </Notice>
        )
      ) : null}
    </Modal>
  );
}

function DocumentReviewRequestModalBody({
  descriptor: explicitDescriptor,
  target,
  initialDocument,
  lockDocument = false,
  initialReviewerId = null,
  initialDestinationDatabaseId = null,
  initialNote = null,
  initialAutoTransitionStatus,
  initialAutoVersionOnApproval,
  initialCreateHandoverTask,
  previousReviewRunId = null,
  onOpenShare,
  onOpenActiveReview,
  onCreated,
  onClose,
  onSubmittingChange,
}: Omit<
  DocumentReviewRequestModalProps,
  | "open"
  | "onOpenChange"
  | "onExitTransitionEnd"
  | "returnFocus"
  | "returnFocusRef"
> & {
  onClose: () => void;
  onSubmittingChange: (submitting: boolean) => void;
}) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const regional = useRegionalPreferences();
  const state = useService(GlobalState);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const folderTree = useServiceOptional(OrganizeService)?.folderTree;
  const destinations = useTaskDestinations();
  const catalog = useAssistantPackage(
    AssistantContext.TaskContainerAssistance,
    !explicitDescriptor,
  );

  const descriptor = useMemo(() => {
    if (explicitDescriptor) return explicitDescriptor;
    if (catalog.error || catalog.data?.workspace?.id !== owner.workspace.id) {
      return undefined;
    }
    return (catalog.data.workspace.assistantPackages ?? []).find(
      isDocumentReviewDescriptor,
    );
  }, [explicitDescriptor, catalog.error, catalog.data, owner.workspace.id]);

  const timeZone = regional.timezone || "UTC";

  const [step, setStep] = useState<0 | 1>(0);
  const [clockNowMs, setClockNowMs] = useState<number>(() => Date.now());
  const [pickerOpen, setPickerOpen] = useState(false);
  const [optionsOpen, setOptionsOpen] = useState<string | null>(null);

  const [selectedDoc, setSelectedDoc] = useState<SelectedReviewDocument | null>(
    () =>
      initialDocument && (initialDocument.id || initialDocument.externalId)
        ? {
            id: initialDocument.id ?? null,
            externalId: initialDocument.externalId ?? null,
            title: initialDocument.title?.trim() ?? "",
          }
        : null,
  );
  const [resolvedDocUuid, setResolvedDocUuid] = useState<string | null>(
    initialDocument?.id ?? null,
  );
  const [docUuidStatus, setDocUuidStatus] = useState<DocUuidStatus>(() =>
    initialDocument?.id
      ? "ready"
      : initialDocument?.externalId
        ? "loading"
        : "idle",
  );
  const [metadataRetryNonce, setMetadataRetryNonce] = useState(0);
  const [docStatusLabel, setDocStatusLabel] = useState<string | null>(null);

  const [taskTitle, setTaskTitle] = useState<string>(() => {
    const initialTitle = initialDocument?.title?.trim();
    return initialTitle
      ? t["com.myoxus.database.review.request.default-title"]({
          title: initialTitle,
        })
      : "";
  });
  const [titleTouched, setTitleTouched] = useState(false);
  const [reviewerId, setReviewerId] = useState<string | null>(
    initialReviewerId ?? null,
  );
  const [reviewerTouched, setReviewerTouched] = useState(
    Boolean(initialReviewerId),
  );
  const [deadlineState, setDeadlineState] = useState<{
    instant: string | null;
    wallTime: string | null;
    preset: DeadlinePreset;
  }>(() => {
    const initial = computePresetDeadlineInstant(7, timeZone);
    return {
      instant: initial,
      wallTime: databaseZonedDateTime(initial, timeZone),
      preset: "7",
    };
  });
  const [deadlineTouched, setDeadlineTouched] = useState(false);
  const [note, setNote] = useState<string>(initialNote ?? "");
  const [autoTransitionStatus, setAutoTransitionStatus] = useState<boolean>(
    initialAutoTransitionStatus ?? true,
  );
  const [autoVersionOnApproval, setAutoVersionOnApproval] = useState<boolean>(
    initialAutoVersionOnApproval ?? true,
  );
  const [createHandoverTask, setCreateHandoverTask] = useState<boolean>(
    initialCreateHandoverTask ?? false,
  );
  const [destinationDatabaseId, setDestinationDatabaseId] = useState<
    string | null
  >(initialDestinationDatabaseId ?? null);

  // Pre-flight tagged by owning docKey so switching documents never leaks stale data.
  const [preflightState, setPreflightState] = useState<{
    docKey: string;
    data: DocumentReviewPreflightFragmentFragment;
  } | null>(null);
  const [preflightLoading, setPreflightLoading] = useState(false);
  const [openingActiveReview, setOpeningActiveReview] = useState(false);

  const [submittedStep1, setSubmittedStep1] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [prepareError, setPrepareError] = useState<string | null>(null);
  const [preparedPlan, setPreparedPlan] =
    useState<PreparedDocumentReviewFragmentFragment | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [startError, setStartError] = useState<string | null>(null);
  const [pendingStartAttempt, setPendingStartAttempt] =
    useState<DocumentReviewStartAttempt | null>(null);
  const [uncertainStart, setUncertainStart] = useState(false);

  const alive = useRef(true);
  const validOwner = useRef(true);
  const preflightEpoch = useRef(0);
  const metadataEpoch = useRef(0);
  const flight = useRef(false);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const onSubmittingChangeRef = useRef(onSubmittingChange);
  onSubmittingChangeRef.current = onSubmittingChange;
  const current = useCallback(() => alive.current && validOwner.current, []);

  // Close & unlock modal immediately if account transitions mid-session (including batched logout-and-return).
  useEffect(() => {
    alive.current = true;
    const sub = owner.server?.account$.subscribe((account) => {
      if (account?.id !== owner.account?.id) {
        validOwner.current = false;
        setSubmitting(false);
        onSubmittingChangeRef.current(false);
        onCloseRef.current();
      }
    });
    return () => {
      alive.current = false;
      sub?.unsubscribe();
    };
  }, [owner.server, owner.account?.id]);

  useEffect(() => {
    onSubmittingChange(submitting);
    return () => onSubmittingChange(false);
  }, [submitting, onSubmittingChange]);

  // Re-project wall-clock input when regional timezone resolves asynchronously.
  useEffect(() => {
    setDeadlineState((prev) =>
      prev.instant
        ? { ...prev, wallTime: databaseZonedDateTime(prev.instant, timeZone) }
        : prev,
    );
  }, [timeZone]);

  const effectiveDestinationId =
    destinationDatabaseId ??
    destinations.defaultDestination?.databaseId ??
    null;

  // GraphQL `documentMetadata` and `documentReviewPreflight` resolve by
  // workspace-local `external_id` (`resolve_external_doc_id`), not internal UUID.
  const docLookupKey = selectedDoc?.externalId ?? selectedDoc?.id ?? null;
  const docExternalId = selectedDoc?.externalId ?? null;

  const preflight =
    docLookupKey && preflightState?.docKey === docLookupKey
      ? preflightState.data
      : null;

  // Canonical reactive folder path from OrganizeService (handles nested folders & cross-workspace links).
  const folderPathNames$ = useMemo(
    () =>
      folderTree && docExternalId
        ? folderTree.folderPathNamesForLinkedDoc$(docExternalId)
        : undefined,
    [folderTree, docExternalId],
  );
  const folderPathNames = useLiveData(folderPathNames$);
  const folderPath =
    folderPathNames && folderPathNames.length > 0
      ? folderPathNames.join(" / ")
      : null;

  // Resolve internal UUID (when launched with externalId) and live status badge.
  useEffect(() => {
    if (!docLookupKey || !owner.server || !owner.account) {
      setResolvedDocUuid(selectedDoc?.id ?? null);
      setDocUuidStatus(selectedDoc?.id ? "ready" : "idle");
      setDocStatusLabel(null);
      return;
    }
    const epoch = ++metadataEpoch.current;
    const hasInitialUuid = Boolean(selectedDoc?.id);
    setResolvedDocUuid(selectedDoc?.id ?? null);
    setDocUuidStatus(hasInitialUuid ? "ready" : "loading");
    setDocStatusLabel(null);
    void owner.server
      .gql({
        query: documentMetadataQuery,
        variables: {
          workspaceId: owner.workspace.id,
          docId: docLookupKey,
        },
      })
      .then(
        (response) => {
          if (!current() || epoch !== metadataEpoch.current) return;
          const metadata = response.documentMetadata;
          const matchesWorkspace =
            !metadata?.workspaceId ||
            metadata.workspaceId === owner.workspace.id;
          if (metadata?.docId && matchesWorkspace) {
            setResolvedDocUuid(metadata.docId);
            setDocUuidStatus("ready");
            const statusField = metadata.fields.find(
              (field) => field.key === "status",
            );
            setDocStatusLabel(statusField?.reference?.label ?? null);
          } else if (!hasInitialUuid) {
            setDocUuidStatus("error");
          }
        },
        () => {
          if (!current() || epoch !== metadataEpoch.current) return;
          if (!hasInitialUuid) {
            setDocUuidStatus("error");
          }
        },
      );
  }, [
    docLookupKey,
    selectedDoc?.id,
    owner.server,
    owner.account,
    owner.workspace.id,
    metadataRetryNonce,
    current,
  ]);

  const runPreflight = useCallback(
    (docKey: string, reviewer: string | null) => {
      if (!owner.server || !owner.account) return;
      const epoch = ++preflightEpoch.current;
      setPreflightLoading(true);
      void fetchDocumentReviewPreflight(
        {
          server: owner.server,
          accountId: owner.account.id,
          workspaceId: owner.workspace.id,
        },
        docKey,
        reviewer,
      ).then(
        (result) => {
          if (!current() || epoch !== preflightEpoch.current) return;
          setPreflightState({ docKey, data: result });
          setPreflightLoading(false);
        },
        () => {
          if (!current() || epoch !== preflightEpoch.current) return;
          setPreflightState((prev) => (prev?.docKey === docKey ? null : prev));
          setPreflightLoading(false);
        },
      );
    },
    [owner.server, owner.account, owner.workspace.id, current],
  );

  useEffect(() => {
    if (!docLookupKey) {
      ++preflightEpoch.current;
      setPreflightState(null);
      setPreflightLoading(false);
      return;
    }
    runPreflight(docLookupKey, reviewerId);
  }, [docLookupKey, reviewerId, runPreflight]);

  // Refresh pre-flight on window focus when reviewer read access failed so
  // sharing the document in another tab updates status immediately.
  useEffect(() => {
    if (!docLookupKey || preflight?.reviewerCanRead !== false) return;
    const handleFocus = () => runPreflight(docLookupKey, reviewerId);
    window.addEventListener("focus", handleFocus);
    return () => window.removeEventListener("focus", handleFocus);
  }, [docLookupKey, reviewerId, preflight?.reviewerCanRead, runPreflight]);

  // Apply smart defaults from current document's pre-flight without overwriting user edits.
  useEffect(() => {
    if (!preflight) return;
    if (!titleTouched && preflight.documentTitle.trim()) {
      setTaskTitle(
        t["com.myoxus.database.review.request.default-title"]({
          title: preflight.documentTitle.trim(),
        }),
      );
    }
    if (!reviewerTouched && !reviewerId && preflight.suggestedReviewerId) {
      setReviewerId(preflight.suggestedReviewerId);
    }
    if (
      !deadlineTouched &&
      preflight.suggestedDeadlineAt &&
      Date.parse(preflight.suggestedDeadlineAt) > Date.now()
    ) {
      const suggested = preflight.suggestedDeadlineAt;
      setDeadlineState({
        instant: suggested,
        wallTime: databaseZonedDateTime(suggested, timeZone),
        preset: "metadata",
      });
    }
  }, [
    preflight,
    titleTouched,
    reviewerTouched,
    reviewerId,
    deadlineTouched,
    timeZone,
    t,
  ]);

  const effectiveAutoStatus =
    autoTransitionStatus && (preflight?.supportsAutoStatusTransition ?? true);
  const effectiveAutoVersion =
    autoVersionOnApproval && (preflight?.canCreateNamedVersion ?? true);

  const applyDeadlineInstant = (
    instant: string | null,
    preset: DeadlinePreset,
  ) => {
    setDeadlineTouched(true);
    setDeadlineState({
      instant,
      wallTime: instant ? databaseZonedDateTime(instant, timeZone) : null,
      preset,
    });
    setPrepareError(null);
  };

  const handleSelectDocument = (doc: DocumentPickerDocument) => {
    setSelectedDoc({
      id: doc.id,
      externalId: doc.externalId,
      title: doc.title,
    });
    setResolvedDocUuid(doc.id);
    setDocUuidStatus("ready");
    setDocStatusLabel(null);
    setPreflightState(null);
    setPrepareError(null);
    setPreparedPlan(null);
    if (!titleTouched) {
      const cleanTitle = doc.title.trim();
      setTaskTitle(
        cleanTitle
          ? t["com.myoxus.database.review.request.default-title"]({
              title: cleanTitle,
            })
          : "",
      );
    }
    if (!reviewerTouched) {
      setReviewerId(null);
    }
    if (!deadlineTouched) {
      const next = computePresetDeadlineInstant(7, timeZone);
      setDeadlineState({
        instant: next,
        wallTime: databaseZonedDateTime(next, timeZone),
        preset: "7",
      });
    }
  };

  const handleOpenActiveReview = async () => {
    const runId = preflight?.activeReviewRunId;
    if (!runId || openingActiveReview || preparing) return;
    if (onOpenActiveReview) {
      onClose();
      onOpenActiveReview(runId);
      return;
    }
    if (!owner.server || !owner.account || !workbench) return;
    setOpeningActiveReview(true);
    try {
      const response = await owner.server.gql({
        query: documentReviewQuery,
        variables: { workspaceId: owner.workspace.id, runId },
      });
      if (!current()) return;
      if (
        response.currentUser?.id !== owner.account.id ||
        response.workspace?.id !== owner.workspace.id
      ) {
        notify.warning({
          title: t["com.myoxus.database.setup.status.unavailable"](),
        });
        return;
      }
      const review = response.workspace.documentReview;
      if (review?.reviewTaskAvailable) {
        onClose();
        workbench.open(
          `/tasks?${new URLSearchParams({
            databaseId: review.acceptedPlan.destinationDatabaseId,
            rowId: review.reviewTaskId,
          })}`,
          { at: "tail" },
        );
      } else if (review?.sourceAvailable) {
        onClose();
        workbench.openDoc(review.acceptedPlan.sourceExternalId, {
          at: "tail",
        });
      } else {
        notify.warning({
          title: t["com.myoxus.database.setup.status.unavailable"](),
        });
      }
    } catch {
      if (current()) {
        notify.error({ title: t["com.myoxus.common.operation-failed"]() });
      }
    } finally {
      if (alive.current) setOpeningActiveReview(false);
    }
  };

  useEffect(() => {
    setClockNowMs(Date.now());
  }, [deadlineState.instant, step]);

  const deadlineInPast = Boolean(
    deadlineState.instant && Date.parse(deadlineState.instant) <= clockNowMs,
  );
  const noteTooLong =
    utf8ByteLength(note.trim()) > DOCUMENT_REVIEW_NOTE_MAX_BYTES;
  const documentError =
    submittedStep1 && !selectedDoc
      ? t["com.myoxus.database.review.request.no-document-selected"]()
      : undefined;
  const titleError =
    submittedStep1 && !taskTitle.trim()
      ? t["com.myoxus.page-properties.property.required"]()
      : undefined;
  const reviewerError =
    submittedStep1 && !reviewerId
      ? t["com.myoxus.page-properties.property.required"]()
      : undefined;
  const deadlineError = deadlineInPast
    ? t["com.myoxus.database.review.request.deadline-must-be-future"]()
    : submittedStep1 && !deadlineState.instant
      ? t["com.myoxus.page-properties.property.required"]()
      : undefined;
  const noteError = noteTooLong
    ? t["com.myoxus.database.review.request.note-too-long"]()
    : undefined;

  const destinationLabel = useMemo(
    () =>
      resolveDestinationLabel(
        destinations.readyDestinations,
        effectiveDestinationId,
        t,
        false,
      ),
    [destinations.readyDestinations, effectiveDestinationId, t],
  );

  const collapsedOptionPills = useMemo(() => {
    const pills: string[] = [];
    if (effectiveAutoStatus) {
      pills.push(t["com.myoxus.database.review.request.options.pill-status"]());
    }
    if (effectiveAutoVersion) {
      pills.push(
        t["com.myoxus.database.review.request.options.pill-version"](),
      );
    }
    if (createHandoverTask) {
      pills.push(
        t["com.myoxus.database.review.request.options.pill-handover"](),
      );
    }
    pills.push(destinationLabel);
    return pills;
  }, [
    effectiveAutoStatus,
    effectiveAutoVersion,
    createHandoverTask,
    destinationLabel,
    t,
  ]);

  const relativeDeadlineLabel = useMemo(
    () =>
      deadlineState.instant
        ? formatRelativeDeadline(deadlineState.instant, t.language, clockNowMs)
        : null,
    [deadlineState.instant, t.language, clockNowMs],
  );

  const resolvedTitle =
    preflight?.documentTitle?.trim() ||
    selectedDoc?.title?.trim() ||
    t["com.myoxus.common.kind.document"]();

  const resolvedTarget = useMemo(() => {
    if (target?.databaseId) {
      return {
        databaseId: target.databaseId,
        taskId: target.taskId ?? null,
      };
    }
    if (effectiveDestinationId) {
      return {
        databaseId: effectiveDestinationId,
        taskId: null,
      };
    }
    return null;
  }, [target, effectiveDestinationId]);

  const canAdvance = Boolean(
    descriptor &&
    resolvedTarget &&
    !preparing &&
    !deadlineInPast &&
    !noteTooLong &&
    docUuidStatus !== "loading" &&
    docUuidStatus !== "error",
  );

  const handlePrepare = async () => {
    setSubmittedStep1(true);
    setPrepareError(null);
    if (
      !descriptor ||
      !resolvedTarget ||
      !resolvedDocUuid ||
      docUuidStatus === "loading" ||
      docUuidStatus === "error" ||
      !taskTitle.trim() ||
      !reviewerId ||
      !deadlineState.instant ||
      Date.parse(deadlineState.instant) <= Date.now() ||
      noteTooLong ||
      flight.current ||
      !current()
    ) {
      return;
    }
    flight.current = true;
    setPreparing(true);
    try {
      const answers = buildReviewAnswers(descriptor, {
        documentId: resolvedDocUuid,
        reviewerId,
        destinationDatabaseId: effectiveDestinationId,
        title: taskTitle,
        deadlineAt: deadlineState.instant,
        deadlineTimeZone: timeZone,
        note,
        autoTransitionStatus: effectiveAutoStatus,
        autoVersionOnApproval: effectiveAutoVersion,
        createHandoverTask,
      });
      const response = await owner.server!.gql({
        query: prepareDocumentReviewQuery,
        variables: {
          workspaceId: owner.workspace.id,
          input: {
            target: resolvedTarget,
            identity: descriptor.identity,
            answers: assistantAnswerPayload(answers),
            locale: normalizeReviewLocale(t.language),
            clientVersion: TEMPLATE_SUGGESTION_CLIENT_VERSION,
            previousReviewRunId: previousReviewRunId ?? null,
          },
        },
      });
      if (!current()) return;
      const prepared = response.workspace?.prepareDocumentReview;
      if (
        response.currentUser?.id !== owner.account?.id ||
        response.workspace?.id !== owner.workspace.id ||
        !prepared ||
        prepared.package.id !== descriptor.identity.id ||
        prepared.package.version !== descriptor.identity.version ||
        prepared.package.digest !== descriptor.identity.digest
      ) {
        throw new Error("Review preparation owner changed");
      }
      setPreparedPlan(prepared);
      // Preserve pending start attempt & uncertain recovery state when returning
      // via Back -> Continue with an identical canonical planDigest.
      if (pendingStartAttempt?.input.planDigest !== prepared.planDigest) {
        setPendingStartAttempt(null);
        setUncertainStart(false);
      }
      setStartError(null);
      setStep(1);
    } catch (error) {
      if (current()) {
        setPrepareError(formatDocumentReviewError(t, error).message);
      }
    } finally {
      flight.current = false;
      if (alive.current) setPreparing(false);
    }
  };

  const handleStart = async () => {
    if (
      !preparedPlan ||
      !preparedPlan.executionAvailable ||
      !owner.server ||
      !owner.account ||
      flight.current ||
      !current()
    ) {
      return;
    }
    flight.current = true;
    setSubmitting(true);
    setStartError(null);

    const reusing =
      pendingStartAttempt &&
      pendingStartAttempt.input.planDigest === preparedPlan.planDigest
        ? pendingStartAttempt
        : null;

    const input: StartDocumentReviewInput = reusing?.input ?? {
      workspaceId: owner.workspace.id,
      target: {
        databaseId: preparedPlan.target.databaseId,
        taskId: preparedPlan.target.taskId ?? null,
      },
      requestId: createOperationUuid(),
      identity: preparedPlan.package,
      answers: assistantAnswerPayload(
        Object.fromEntries(
          preparedPlan.answers.map((entry) => [entry.input, entry.value]),
        ),
      ),
      locale: preparedPlan.locale,
      clientVersion: preparedPlan.clientVersion,
      planDigest: preparedPlan.planDigest,
      previousReviewRunId: preparedPlan.previousReviewRunId ?? null,
    };

    const attempt: DocumentReviewStartAttempt = { input };
    const attemptKey = documentReviewStartAttemptKey(
      owner.server.id,
      owner.account.id,
      owner.workspace.id,
      input.requestId,
    );

    let rpcSent = false;
    try {
      await saveDocumentReviewStartAttempt(state, attemptKey, attempt);
      if (!current()) return;
      setPendingStartAttempt(attempt);

      let confirmed: DocumentReviewFragmentFragment | null = null;
      if (uncertainStart && reusing) {
        rpcSent = true;
        const readback = await owner.server.gql({
          query: documentReviewRequestQuery,
          variables: {
            workspaceId: owner.workspace.id,
            requestId: input.requestId,
          },
        });
        if (!current()) return;
        if (
          readback.currentUser?.id === owner.account.id &&
          readback.workspace?.id === owner.workspace.id &&
          readback.workspace.documentReviewRequest
        ) {
          confirmed = readback.workspace.documentReviewRequest;
        }
      }

      if (!confirmed) {
        rpcSent = true;
        const response = await owner.server.gql({
          query: startDocumentReviewMutation,
          variables: { input },
        });
        if (!current()) return;
        confirmed = response.startDocumentReview;
      }

      if (
        !confirmed ||
        confirmed.run.workspaceId !== owner.workspace.id ||
        confirmed.run.origin !== WorkspaceAutomationRunOrigin.DocumentReview ||
        confirmed.run.requestId !== input.requestId
      ) {
        throw new Error("Review receipt owner mismatch");
      }

      // Immediately clear per-requestId transport once server receipt is confirmed.
      // Never block confirmed completion on local storage cleanup errors.
      await saveDocumentReviewStartAttempt(state, attemptKey, undefined).catch(
        () => {},
      );
      if (!current()) return;
      setPendingStartAttempt(null);
      setUncertainStart(false);

      notify.success({
        title: t["com.myoxus.database.review.request.created-toast"](),
        message: confirmed.documentTitle ?? preparedPlan.title,
      });
      notifyDocumentReviewsChanged(
        owner.workspace.id,
        confirmed.acceptedPlan.sourceExternalId,
      );
      onCreated?.(confirmed);
      onClose();
    } catch (error) {
      if (!current()) return;
      if (!rpcSent) {
        setStartError(t["com.myoxus.common.operation-failed"]());
        return;
      }
      const mapped = formatDocumentReviewError(t, error);
      if (mapped.deterministic) {
        await saveDocumentReviewStartAttempt(
          state,
          attemptKey,
          undefined,
        ).catch(() => {});
        if (!current()) return;
        setPendingStartAttempt(null);
        setUncertainStart(false);
        setStartError(mapped.message);
      } else {
        setUncertainStart(true);
        setStartError(t["com.myoxus.database.setup.status.unknown"]());
      }
    } finally {
      flight.current = false;
      if (alive.current) {
        setSubmitting(false);
      }
      onSubmittingChangeRef.current(false);
    }
  };

  if (!explicitDescriptor && catalog.isLoading) {
    return (
      <Group justify="center" py="lg">
        <Loading />
      </Group>
    );
  }

  if (!descriptor) {
    return (
      <Stack gap="md">
        <Notice tone="warning">
          {t["com.myoxus.database.setup.status.unavailable"]()}
        </Notice>
        <DialogFooterActions>
          <Button variant="secondary" onClick={onClose}>
            {t.Cancel()}
          </Button>
          {!explicitDescriptor ? (
            <Button
              variant="primary"
              onClick={() =>
                void catalog.mutate(undefined, {
                  revalidate: true,
                  throwOnError: false,
                })
              }
            >
              {t.Retry()}
            </Button>
          ) : null}
        </DialogFooterActions>
      </Stack>
    );
  }

  return (
    <Stack gap="md" style={{ paddingInlineEnd: "var(--mantine-spacing-xs)" }}>
      <Stepper
        active={step}
        ariaLabel={t["com.myoxus.database.review.request.stepper-label"]()}
      >
        <StepperStep
          label={t["com.myoxus.database.review.request.step-configure"]()}
        />
        <StepperStep
          label={t["com.myoxus.database.review.request.step-confirm"]()}
        />
      </Stepper>

      {step === 0 ? (
        <DocumentReviewConfigureStep
          selectedDoc={selectedDoc}
          resolvedTitle={resolvedTitle}
          docStatusLabel={docStatusLabel}
          folderPath={folderPath}
          docUuidStatus={docUuidStatus}
          onRetryMetadata={() => setMetadataRetryNonce((n) => n + 1)}
          lockDocument={lockDocument}
          onOpenPicker={() => setPickerOpen(true)}
          documentError={documentError}
          preflight={preflight}
          preflightLoading={preflightLoading}
          openingActiveReview={openingActiveReview}
          onOpenActiveReview={() => void handleOpenActiveReview()}
          docLookupKey={docLookupKey}
          docExternalId={docExternalId}
          onOpenShare={onOpenShare}
          onOpenDoc={
            workbench
              ? (externalId) => workbench.openDoc(externalId, { at: "tail" })
              : undefined
          }
          taskTitle={taskTitle}
          titleError={titleError}
          onTitleChange={(value) => {
            setTitleTouched(true);
            setTaskTitle(value);
            setPrepareError(null);
          }}
          reviewerId={reviewerId}
          reviewerError={reviewerError}
          onReviewerChange={(next) => {
            setReviewerTouched(true);
            setReviewerId(next);
            setPrepareError(null);
          }}
          deadlinePreset={deadlineState.preset}
          deadlineWallTime={deadlineState.wallTime}
          deadlineError={deadlineError}
          relativeDeadlineLabel={relativeDeadlineLabel}
          timeZone={timeZone}
          onSelectDeadlinePreset={(days) =>
            applyDeadlineInstant(
              computePresetDeadlineInstant(days, timeZone),
              String(days) as "3" | "7" | "14",
            )
          }
          onSelectMetadataDeadline={() => {
            if (preflight?.suggestedDeadlineAt) {
              applyDeadlineInstant(preflight.suggestedDeadlineAt, "metadata");
            }
          }}
          onDeadlineWallTimeChange={(wall) => {
            setDeadlineTouched(true);
            setPrepareError(null);
            if (!wall) {
              setDeadlineState({
                instant: null,
                wallTime: null,
                preset: "custom",
              });
              return;
            }
            setDeadlineState({
              instant: databaseWallTimeToInstant(wall, timeZone),
              wallTime: wall,
              preset: "custom",
            });
          }}
          note={note}
          noteError={noteError}
          onNoteChange={(value) => {
            setNote(value);
            setPrepareError(null);
          }}
          optionsOpen={optionsOpen}
          onOptionsOpenChange={setOptionsOpen}
          collapsedOptionPills={collapsedOptionPills}
          effectiveAutoStatus={effectiveAutoStatus}
          onAutoStatusChange={setAutoTransitionStatus}
          effectiveAutoVersion={effectiveAutoVersion}
          onAutoVersionChange={setAutoVersionOnApproval}
          createHandoverTask={createHandoverTask}
          onHandoverTaskChange={setCreateHandoverTask}
          effectiveDestinationId={effectiveDestinationId}
          readyDestinations={destinations.readyDestinations}
          destinationError={Boolean(destinations.destinationError)}
          onDestinationChange={(value) => {
            setDestinationDatabaseId(value);
            setPrepareError(null);
          }}
          preparing={preparing}
          canAdvance={canAdvance}
          prepareError={prepareError}
          onCancel={onClose}
          onNext={() => void handlePrepare()}
        />
      ) : preparedPlan ? (
        <DocumentReviewConfirmStep
          preparedPlan={preparedPlan}
          resolvedTitle={resolvedTitle}
          nowMs={clockNowMs}
          destinationLabel={resolveDestinationLabel(
            destinations.readyDestinations,
            preparedPlan.destinationDatabaseId,
            t,
            true,
          )}
          supportsAutoStatus={
            preparedPlan.autoTransitionStatus &&
            (preflight?.supportsAutoStatusTransition ?? true)
          }
          onOpenDoc={
            workbench
              ? () =>
                  workbench.openDoc(preparedPlan.sourceExternalId, {
                    at: "tail",
                  })
              : undefined
          }
          submitting={submitting}
          startError={startError}
          onBack={() => {
            setStep(0);
            setStartError(null);
          }}
          onSubmit={() => void handleStart()}
        />
      ) : null}

      {!lockDocument ? (
        <DatabaseDocumentPicker
          open={pickerOpen}
          onOpenChange={setPickerOpen}
          workspaceId={owner.workspace.id}
          currentDocumentId={resolvedDocUuid}
          onSelect={handleSelectDocument}
        />
      ) : null}
    </Stack>
  );
}

function DocumentReviewConfigureStep({
  selectedDoc,
  resolvedTitle,
  docStatusLabel,
  folderPath,
  docUuidStatus,
  onRetryMetadata,
  lockDocument,
  onOpenPicker,
  documentError,
  preflight,
  preflightLoading,
  openingActiveReview,
  onOpenActiveReview,
  docLookupKey,
  docExternalId,
  onOpenShare,
  onOpenDoc,
  taskTitle,
  titleError,
  onTitleChange,
  reviewerId,
  reviewerError,
  onReviewerChange,
  deadlinePreset,
  deadlineWallTime,
  deadlineError,
  relativeDeadlineLabel,
  timeZone,
  onSelectDeadlinePreset,
  onSelectMetadataDeadline,
  onDeadlineWallTimeChange,
  note,
  noteError,
  onNoteChange,
  optionsOpen,
  onOptionsOpenChange,
  collapsedOptionPills,
  effectiveAutoStatus,
  onAutoStatusChange,
  effectiveAutoVersion,
  onAutoVersionChange,
  createHandoverTask,
  onHandoverTaskChange,
  effectiveDestinationId,
  readyDestinations,
  destinationError,
  onDestinationChange,
  preparing,
  canAdvance,
  prepareError,
  onCancel,
  onNext,
}: {
  selectedDoc: SelectedReviewDocument | null;
  resolvedTitle: string;
  docStatusLabel: string | null;
  folderPath: string | null;
  docUuidStatus: DocUuidStatus;
  onRetryMetadata: () => void;
  lockDocument: boolean;
  onOpenPicker: () => void;
  documentError?: string;
  preflight: DocumentReviewPreflightFragmentFragment | null;
  preflightLoading: boolean;
  openingActiveReview: boolean;
  onOpenActiveReview: () => void;
  docLookupKey: string | null;
  docExternalId: string | null;
  onOpenShare?: (docExternalId: string) => void;
  onOpenDoc?: (docExternalId: string) => void;
  taskTitle: string;
  titleError?: string;
  onTitleChange: (value: string) => void;
  reviewerId: string | null;
  reviewerError?: string;
  onReviewerChange: (reviewerId: string | null) => void;
  deadlinePreset: DeadlinePreset;
  deadlineWallTime: string | null;
  deadlineError?: string;
  relativeDeadlineLabel: string | null;
  timeZone: string;
  onSelectDeadlinePreset: (days: 3 | 7 | 14) => void;
  onSelectMetadataDeadline: () => void;
  onDeadlineWallTimeChange: (wall: string | null) => void;
  note: string;
  noteError?: string;
  onNoteChange: (value: string) => void;
  optionsOpen: string | null;
  onOptionsOpenChange: (next: string | null) => void;
  collapsedOptionPills: readonly string[];
  effectiveAutoStatus: boolean;
  onAutoStatusChange: (checked: boolean) => void;
  effectiveAutoVersion: boolean;
  onAutoVersionChange: (checked: boolean) => void;
  createHandoverTask: boolean;
  onHandoverTaskChange: (checked: boolean) => void;
  effectiveDestinationId: string | null;
  readyDestinations: readonly TaskDestination[];
  destinationError: boolean;
  onDestinationChange: (databaseId: string | null) => void;
  preparing: boolean;
  canAdvance: boolean;
  prepareError: string | null;
  onCancel: () => void;
  onNext: () => void;
}) {
  const t = useI18n();

  const autoStatusDescription =
    preflight && !preflight.supportsAutoStatusTransition
      ? preflight.activeStatusSchemaKey === "simple"
        ? t[
            "com.myoxus.database.review.request.options.auto-status-simple-hint"
          ]()
        : t[
            "com.myoxus.database.review.request.options.auto-status-unavailable"
          ]()
      : t[
          "com.myoxus.database.review.request.options.auto-status-description"
        ]();

  return (
    <Stack gap="md" data-testid="document-review-step-configure">
      <FormRow
        label={t["com.myoxus.common.kind.document"]()}
        error={documentError}
      >
        <Stack gap="xs">
          {selectedDoc ? (
            <Card
              withBorder
              padding="sm"
              data-testid="document-review-selected-doc"
            >
              <Group
                justify="space-between"
                align="flex-start"
                gap="sm"
                wrap="nowrap"
              >
                <Group
                  gap="sm"
                  align="flex-start"
                  wrap="nowrap"
                  style={{ minWidth: 0, flex: 1 }}
                >
                  <ThemeIcon
                    variant="light"
                    size="md"
                    style={{ flex: "0 0 auto" }}
                  >
                    <FileClockIcon />
                  </ThemeIcon>
                  <Stack gap="2xs" style={{ minWidth: 0, flex: 1 }}>
                    <MyoxusText
                      typographySlot="label"
                      lineClamp={2}
                      title={resolvedTitle}
                      data-testid="document-review-selected-doc-title"
                    >
                      {resolvedTitle}
                    </MyoxusText>
                    {docStatusLabel || folderPath ? (
                      <Group gap="xs" wrap="wrap">
                        {docStatusLabel ? (
                          <Badge
                            tone="neutral"
                            data-testid="document-review-selected-doc-status"
                          >
                            {docStatusLabel}
                          </Badge>
                        ) : null}
                        {folderPath ? (
                          <Group
                            gap="2xs"
                            wrap="nowrap"
                            style={{ minWidth: 0 }}
                          >
                            <FolderIcon />
                            <MyoxusText
                              tone="secondary"
                              typographySlot="caption"
                              truncate
                              title={folderPath}
                            >
                              {folderPath}
                            </MyoxusText>
                          </Group>
                        ) : null}
                      </Group>
                    ) : null}
                  </Stack>
                </Group>
                {!lockDocument ? (
                  <Button
                    variant="secondary"
                    disabled={preparing}
                    onClick={onOpenPicker}
                    data-testid="document-review-change-doc"
                  >
                    {t["com.myoxus.database.review.request.change-document"]()}
                  </Button>
                ) : null}
              </Group>
            </Card>
          ) : (
            <Card withBorder padding="sm">
              <Group
                justify="space-between"
                align="center"
                gap="sm"
                wrap="wrap"
              >
                <Group gap="sm" wrap="nowrap">
                  <ThemeIcon variant="light" size="md">
                    <FileIcon />
                  </ThemeIcon>
                  <MyoxusText tone="secondary" typographySlot="body-small">
                    {t[
                      "com.myoxus.database.review.request.no-document-selected"
                    ]()}
                  </MyoxusText>
                </Group>
                <Button
                  variant="secondary"
                  disabled={preparing}
                  onClick={onOpenPicker}
                  data-testid="document-review-pick-doc"
                >
                  {t["com.myoxus.database.review.request.select-document"]()}
                </Button>
              </Group>
            </Card>
          )}

          {docUuidStatus === "error" ? (
            <Notice
              tone="warning"
              data-testid="document-review-doc-resolve-error"
            >
              <Group
                justify="space-between"
                align="center"
                gap="sm"
                wrap="wrap"
              >
                <MyoxusText typographySlot="body-small">
                  {t["com.myoxus.database.review.error.source-unavailable"]()}
                </MyoxusText>
                <Button
                  variant="secondary"
                  disabled={preparing}
                  onClick={onRetryMetadata}
                  data-testid="document-review-retry-doc"
                >
                  {t.Retry()}
                </Button>
              </Group>
            </Notice>
          ) : null}
        </Stack>
      </FormRow>

      {preflight?.activeReviewRunId ? (
        <Notice
          tone="info"
          title={t[
            "com.myoxus.database.review.request.preflight.active-review-title"
          ]()}
          data-testid="document-review-preflight-active"
        >
          <Stack gap="xs">
            <MyoxusText typographySlot="body-small">
              {t[
                "com.myoxus.database.review.request.preflight.active-review-body"
              ]()}
            </MyoxusText>
            <Group gap="xs">
              <Button
                variant="secondary"
                disabled={preparing}
                loading={openingActiveReview}
                onClick={onOpenActiveReview}
                data-testid="document-review-open-active"
              >
                {t[
                  "com.myoxus.database.review.request.preflight.open-active-review"
                ]()}
              </Button>
            </Group>
          </Stack>
        </Notice>
      ) : null}

      {preflight &&
      (preflight.missingRequiredMetadataCount > 0 ||
        preflight.unresolvedCommentCount > 0) ? (
        <Notice tone="info" data-testid="document-review-preflight-hints">
          <Stack gap="2xs">
            {preflight.missingRequiredMetadataCount > 0 ? (
              <MyoxusText typographySlot="body-small">
                {preflight.missingRequiredMetadataCount === 1
                  ? t[
                      "com.myoxus.database.review.request.preflight.missing-metadata_one"
                    ]({ count: preflight.missingRequiredMetadataCount })
                  : t[
                      "com.myoxus.database.review.request.preflight.missing-metadata_other"
                    ]({ count: preflight.missingRequiredMetadataCount })}
              </MyoxusText>
            ) : null}
            {preflight.unresolvedCommentCount > 0 ? (
              <MyoxusText typographySlot="body-small">
                {preflight.unresolvedCommentCount === 1
                  ? t[
                      "com.myoxus.database.review.request.preflight.unresolved-comments_one"
                    ]({ count: preflight.unresolvedCommentCount })
                  : t[
                      "com.myoxus.database.review.request.preflight.unresolved-comments_other"
                    ]({ count: preflight.unresolvedCommentCount })}
              </MyoxusText>
            ) : null}
          </Stack>
        </Notice>
      ) : null}

      <FormRow
        label={t["com.myoxus.database.review.request.task-title"]()}
        error={titleError}
      >
        <Input
          value={taskTitle}
          onChange={onTitleChange}
          disabled={preparing}
          data-testid="document-review-title-input"
        />
      </FormRow>

      <FormRow
        label={t["com.myoxus.database.review.request.reviewer"]()}
        error={reviewerError}
      >
        <Stack gap="xs">
          <MemberSelectorInline
            selectionMode="single"
            selected={reviewerId ? [reviewerId] : []}
            readonly={preparing}
            placeholder={t[
              "com.myoxus.database.review.request.reviewer-placeholder"
            ]()}
            onChange={(ids) => onReviewerChange(ids[0] ?? null)}
          />
          {docLookupKey && reviewerId && preflightLoading ? (
            <Group gap="xs" data-testid="document-review-preflight-loading">
              <Loading size="xs" />
              <MyoxusText tone="secondary" typographySlot="caption">
                {t["com.myoxus.database.review.request.preflight.checking"]()}
              </MyoxusText>
            </Group>
          ) : null}
          {docLookupKey &&
          reviewerId &&
          !preflightLoading &&
          preflight?.reviewerCanRead === true &&
          preflight?.reviewerCanDecide === true ? (
            <Group gap="xs" data-testid="document-review-preflight-ok">
              <StatusDot
                tone="success"
                label={t[
                  "com.myoxus.database.review.request.preflight.can-review"
                ]()}
              />
            </Group>
          ) : null}
          {docLookupKey &&
          reviewerId &&
          !preflightLoading &&
          preflight?.reviewerCanRead === false ? (
            <Notice
              tone="warning"
              title={t[
                "com.myoxus.database.review.request.preflight.no-read-title"
              ]()}
              data-testid="document-review-preflight-no-read"
            >
              <Stack gap="xs">
                <MyoxusText typographySlot="body-small">
                  {t[
                    "com.myoxus.database.review.request.preflight.no-read-body"
                  ]()}
                </MyoxusText>
                {docExternalId && (onOpenShare || onOpenDoc) ? (
                  <Group gap="xs">
                    {onOpenShare ? (
                      <Button
                        variant="secondary"
                        prefix={<ShareIcon />}
                        onClick={() => onOpenShare(docExternalId)}
                        data-testid="document-review-preflight-share"
                      >
                        {t[
                          "com.myoxus.database.review.request.preflight.open-share"
                        ]()}
                      </Button>
                    ) : onOpenDoc ? (
                      <Button
                        variant="secondary"
                        prefix={<ExternalLinkIcon />}
                        onClick={() => onOpenDoc(docExternalId)}
                        data-testid="document-review-preflight-open-doc"
                      >
                        {t["com.myoxus.database.document_link.open"]()}
                      </Button>
                    ) : null}
                  </Group>
                ) : null}
              </Stack>
            </Notice>
          ) : null}
          {docLookupKey &&
          reviewerId &&
          !preflightLoading &&
          preflight?.reviewerCanDecide === false ? (
            <Notice
              tone="error"
              title={t[
                "com.myoxus.database.review.request.preflight.cannot-decide-title"
              ]()}
              data-testid="document-review-preflight-cannot-decide"
            >
              <MyoxusText typographySlot="body-small">
                {t[
                  "com.myoxus.database.review.request.preflight.cannot-decide-body"
                ]()}
              </MyoxusText>
            </Notice>
          ) : null}
        </Stack>
      </FormRow>

      <FormRow
        label={t["com.myoxus.database.review.request.deadline"]()}
        error={deadlineError}
        help={
          relativeDeadlineLabel
            ? `${relativeDeadlineLabel} · ${timeZone}`
            : timeZone
        }
      >
        <Stack gap="xs">
          <Group
            gap="xs"
            wrap="wrap"
            data-testid="document-review-deadline-presets"
          >
            {DEADLINE_PRESET_DAYS.map((days) => {
              const presetKey = String(days) as "3" | "7" | "14";
              return (
                <Button
                  key={days}
                  variant={
                    deadlinePreset === presetKey ? "primary" : "secondary"
                  }
                  disabled={preparing}
                  onClick={() => onSelectDeadlinePreset(days)}
                  data-testid={`document-review-deadline-preset-${days}`}
                >
                  {t["com.myoxus.database.review.request.deadline-preset-days"](
                    {
                      days: String(days),
                    },
                  )}
                </Button>
              );
            })}
            {preflight?.suggestedDeadlineAt ? (
              <Button
                variant={
                  deadlinePreset === "metadata" ? "primary" : "secondary"
                }
                disabled={preparing}
                onClick={onSelectMetadataDeadline}
                data-testid="document-review-deadline-preset-metadata"
              >
                {t[
                  "com.myoxus.database.review.request.deadline-preset-metadata"
                ]()}
              </Button>
            ) : null}
          </Group>
          <LocalizedDateTimeInput
            aria-label={t["com.myoxus.database.review.request.deadline"]()}
            locale={t.language}
            disabled={preparing}
            clearable
            value={deadlineWallTime}
            onChange={(next) =>
              onDeadlineWallTimeChange(typeof next === "string" ? next : null)
            }
          />
        </Stack>
      </FormRow>

      <Textarea
        label={t["com.myoxus.database.review.request.note"]()}
        placeholder={t["com.myoxus.database.review.request.note-placeholder"]()}
        value={note}
        onChange={onNoteChange}
        autosize
        minRows={2}
        maxRows={5}
        disabled={preparing}
        error={noteError}
        data-testid="document-review-note-input"
      />

      <Accordion
        variant="contained"
        radius="sm"
        value={optionsOpen}
        onChange={(next) =>
          onOptionsOpenChange(typeof next === "string" ? next : null)
        }
        data-testid="document-review-options-accordion"
      >
        <AccordionItem value="options">
          <AccordionControl data-testid="document-review-options-toggle">
            <Stack gap="2xs">
              <MyoxusText typographySlot="label">
                {t["com.myoxus.database.review.request.options.title"]()}
              </MyoxusText>
              {optionsOpen !== "options" ? (
                <MyoxusText
                  tone="secondary"
                  typographySlot="caption"
                  data-testid="document-review-options-summary"
                >
                  {collapsedOptionPills.join(" · ")}
                </MyoxusText>
              ) : null}
            </Stack>
          </AccordionControl>
          <AccordionPanel>
            <Stack gap="sm">
              <SettingsSwitchRow
                label={t[
                  "com.myoxus.database.review.request.options.auto-status"
                ]()}
                description={autoStatusDescription}
                checked={effectiveAutoStatus}
                disabled={
                  preparing ||
                  Boolean(preflight && !preflight.supportsAutoStatusTransition)
                }
                separated
                testId="document-review-opt-auto-status"
                onChange={onAutoStatusChange}
              />
              <SettingsSwitchRow
                label={t[
                  "com.myoxus.database.review.request.options.auto-version"
                ]()}
                description={
                  preflight && !preflight.canCreateNamedVersion
                    ? t[
                        "com.myoxus.database.review.request.options.auto-version-unavailable"
                      ]()
                    : t[
                        "com.myoxus.database.review.request.options.auto-version-description"
                      ]()
                }
                checked={effectiveAutoVersion}
                disabled={
                  preparing ||
                  Boolean(preflight && !preflight.canCreateNamedVersion)
                }
                separated
                testId="document-review-opt-auto-version"
                onChange={onAutoVersionChange}
              />
              <SettingsSwitchRow
                label={t[
                  "com.myoxus.database.review.request.options.handover-task"
                ]()}
                description={t[
                  "com.myoxus.database.review.request.options.handover-task-description"
                ]()}
                checked={createHandoverTask}
                disabled={preparing}
                separated
                testId="document-review-opt-handover"
                onChange={onHandoverTaskChange}
              />
              <FormSelect
                label={t[
                  "com.myoxus.database.review.request.options.destination"
                ]()}
                error={
                  destinationError
                    ? t["com.myoxus.database.row_detail.unavailable"]()
                    : undefined
                }
                disabled={preparing || destinationError}
                value={effectiveDestinationId}
                allowDeselect={false}
                data={readyDestinations.map((destination) => ({
                  value: destination.databaseId,
                  label: destination.workspaceTasks
                    ? t["com.myoxus.database.tasks.workspace-tasks"]()
                    : destination.title,
                }))}
                onChange={onDestinationChange}
                data-testid="document-review-opt-destination"
              />
            </Stack>
          </AccordionPanel>
        </AccordionItem>
      </Accordion>

      {prepareError ? (
        <Notice tone="error" data-testid="document-review-prepare-error">
          {prepareError}
        </Notice>
      ) : null}

      <Divider />
      <DialogFooterActions>
        <Button
          variant="secondary"
          disabled={preparing}
          onClick={onCancel}
          data-testid="document-review-cancel"
        >
          {t.Cancel()}
        </Button>
        <Button
          variant="primary"
          loading={preparing}
          disabled={!canAdvance}
          onClick={onNext}
          data-testid="document-review-next"
        >
          {t["com.myoxus.database.review.request.next"]()}
        </Button>
      </DialogFooterActions>
    </Stack>
  );
}

function DocumentReviewConfirmStep({
  preparedPlan,
  resolvedTitle,
  nowMs,
  destinationLabel,
  supportsAutoStatus,
  onOpenDoc,
  submitting,
  startError,
  onBack,
  onSubmit,
}: {
  preparedPlan: PreparedDocumentReviewFragmentFragment;
  resolvedTitle: string;
  nowMs: number;
  destinationLabel: string;
  supportsAutoStatus: boolean;
  onOpenDoc?: () => void;
  submitting: boolean;
  startError: string | null;
  onBack: () => void;
  onSubmit: () => void;
}) {
  const t = useI18n();
  const regional = useRegionalPreferences();
  const relativeDeadline = formatRelativeDeadline(
    preparedPlan.deadlineAt,
    t.language,
    nowMs,
  );
  const hasAutomations =
    supportsAutoStatus ||
    preparedPlan.autoVersionOnApproval ||
    preparedPlan.createHandoverTask;

  return (
    <Stack gap="md" data-testid="document-review-step-confirm">
      {!preparedPlan.executionAvailable ? (
        <Notice tone="warning">
          {t["com.myoxus.database.setup.status.unavailable"]()}
        </Notice>
      ) : null}

      <Card withBorder padding="md">
        <DataList
          orientation="horizontal"
          size="sm"
          labelWidth={0}
          styles={SUMMARY_DATA_LIST_STYLES}
          data-testid="document-review-summary-list"
        >
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.common.kind.document"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              {onOpenDoc ? (
                <InlineActionButton
                  onClick={onOpenDoc}
                  data-testid="document-review-summary-doc-link"
                >
                  {resolvedTitle}
                </InlineActionButton>
              ) : (
                <MyoxusText>{resolvedTitle}</MyoxusText>
              )}
            </DataList.ItemValue>
          </DataList.Item>
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.database.review.request.task-title"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              <MyoxusText>{preparedPlan.title}</MyoxusText>
            </DataList.ItemValue>
          </DataList.Item>
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.database.review.request.reviewer"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              <MemberSelectorInline
                readonly
                selectionMode="single"
                selected={[preparedPlan.reviewerId]}
                onChange={() => {}}
              />
            </DataList.ItemValue>
          </DataList.Item>
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.database.review.request.deadline"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              <Stack gap="2xs">
                <MyoxusText>
                  {formatDateTime(preparedPlan.deadlineAt, t.language, {
                    ...regional,
                    timezone: preparedPlan.deadlineTimeZone,
                  })}
                </MyoxusText>
                <MyoxusText tone="secondary" typographySlot="caption">
                  {relativeDeadline
                    ? `${relativeDeadline} · ${preparedPlan.deadlineTimeZone}`
                    : preparedPlan.deadlineTimeZone}
                </MyoxusText>
              </Stack>
            </DataList.ItemValue>
          </DataList.Item>
          {preparedPlan.note ? (
            <DataList.Item>
              <DataList.ItemLabel>
                {t["com.myoxus.database.review.request.note"]()}
              </DataList.ItemLabel>
              <DataList.ItemValue>
                <MyoxusText style={{ whiteSpace: "pre-wrap" }}>
                  {preparedPlan.note}
                </MyoxusText>
              </DataList.ItemValue>
            </DataList.Item>
          ) : null}
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.database.review.request.options.destination"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              <MyoxusText>{destinationLabel}</MyoxusText>
            </DataList.ItemValue>
          </DataList.Item>
          <DataList.Item>
            <DataList.ItemLabel>
              {t["com.myoxus.database.review.request.summary.automations"]()}
            </DataList.ItemLabel>
            <DataList.ItemValue>
              {hasAutomations ? (
                <BadgeList>
                  {supportsAutoStatus ? (
                    <BadgeListItem>
                      <Badge tone="info">
                        {t[
                          "com.myoxus.database.review.request.options.pill-status"
                        ]()}
                      </Badge>
                    </BadgeListItem>
                  ) : null}
                  {preparedPlan.autoVersionOnApproval ? (
                    <BadgeListItem>
                      <Badge tone="info">
                        {t[
                          "com.myoxus.database.review.request.options.pill-version"
                        ]()}
                      </Badge>
                    </BadgeListItem>
                  ) : null}
                  {preparedPlan.createHandoverTask ? (
                    <BadgeListItem>
                      <Badge tone="info">
                        {t[
                          "com.myoxus.database.review.request.options.pill-handover"
                        ]()}
                      </Badge>
                    </BadgeListItem>
                  ) : null}
                </BadgeList>
              ) : (
                <MyoxusText tone="secondary" typographySlot="body-small">
                  {t["com.myoxus.database.review.request.options.none"]()}
                </MyoxusText>
              )}
            </DataList.ItemValue>
          </DataList.Item>
        </DataList>
      </Card>

      <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="sm">
        <Card
          withBorder
          padding="sm"
          data-testid="document-review-outcome-approve"
        >
          <Stack gap="xs">
            <Group gap="xs" wrap="nowrap">
              <CheckCircleIcon />
              <MyoxusText typographySlot="label">
                {t["com.myoxus.database.review.request.summary.on-approve"]()}
              </MyoxusText>
            </Group>
            <Stack gap="2xs">
              <MyoxusText tone="secondary" typographySlot="body-small">
                •{" "}
                {t["com.myoxus.database.review.request.summary.approve-task"]()}
              </MyoxusText>
              {supportsAutoStatus ? (
                <MyoxusText tone="secondary" typographySlot="body-small">
                  •{" "}
                  {t[
                    "com.myoxus.database.review.request.summary.approve-status"
                  ]()}
                </MyoxusText>
              ) : null}
              {preparedPlan.autoVersionOnApproval ? (
                <MyoxusText tone="secondary" typographySlot="body-small">
                  •{" "}
                  {t[
                    "com.myoxus.database.review.request.summary.approve-version"
                  ]()}
                </MyoxusText>
              ) : null}
              {preparedPlan.createHandoverTask ? (
                <MyoxusText tone="secondary" typographySlot="body-small">
                  •{" "}
                  {t[
                    "com.myoxus.database.review.request.summary.approve-handover"
                  ]()}
                </MyoxusText>
              ) : null}
            </Stack>
          </Stack>
        </Card>
        <Card
          withBorder
          padding="sm"
          data-testid="document-review-outcome-changes"
        >
          <Stack gap="xs">
            <Group gap="xs" wrap="nowrap">
              <AlertTriangleIcon />
              <MyoxusText typographySlot="label">
                {t["com.myoxus.database.review.request.summary.on-changes"]()}
              </MyoxusText>
            </Group>
            <Stack gap="2xs">
              <MyoxusText tone="secondary" typographySlot="body-small">
                •{" "}
                {t["com.myoxus.database.review.request.summary.changes-task"]()}
              </MyoxusText>
              {supportsAutoStatus ? (
                <MyoxusText tone="secondary" typographySlot="body-small">
                  •{" "}
                  {t[
                    "com.myoxus.database.review.request.summary.changes-status"
                  ]()}
                </MyoxusText>
              ) : null}
              <MyoxusText tone="secondary" typographySlot="body-small">
                •{" "}
                {t[
                  "com.myoxus.database.review.request.summary.changes-resubmit"
                ]()}
              </MyoxusText>
            </Stack>
          </Stack>
        </Card>
      </SimpleGrid>

      <Notice tone="neutral" data-testid="document-review-access-note">
        <MyoxusText typographySlot="body-small">
          {t["com.myoxus.database.review.request.access-unchanged"]()}
        </MyoxusText>
      </Notice>

      {startError ? (
        <Notice tone="error" data-testid="document-review-start-error">
          {startError}
        </Notice>
      ) : null}

      <Divider />
      <DialogFooterActions>
        <Button
          variant="secondary"
          disabled={submitting}
          onClick={onBack}
          data-testid="document-review-back"
        >
          {t["common.back"]()}
        </Button>
        <Button
          variant="primary"
          loading={submitting}
          disabled={!preparedPlan.executionAvailable || submitting}
          onClick={onSubmit}
          data-testid="document-review-submit"
        >
          {t["com.myoxus.database.review.request.submit"]()}
        </Button>
      </DialogFooterActions>
    </Stack>
  );
}
