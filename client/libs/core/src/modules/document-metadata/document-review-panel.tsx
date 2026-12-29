// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DocumentInfoSection } from "@myoxus/core/components/document-info";
import { useGuard } from "@myoxus/core/components/guard";
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import {
  fetchDocumentReviewsForDocument,
  notifyDocumentReviewsChanged,
  subscribeDocumentReviewsChanged,
} from "@myoxus/core/modules/database/assistance/document-review-client";
import {
  DocumentReviewDecisionView,
  documentReviewStateLabel,
  documentReviewStateTone,
} from "@myoxus/core/modules/database/assistance/document-review";
import { DocumentReviewRequestModal } from "@myoxus/core/modules/database/assistance/document-review-request-modal";
import { classifyDatabaseError } from "@myoxus/core/modules/database/route-state";
import {
  useTaskDestinations,
  useTaskIdentity,
} from "@myoxus/core/modules/database/tasks/use-workspace-tasks";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import type { HistoryMode } from "@myoxus/core/modules/doc-versioning/history-navigation";
import { formatRegionalDateTime } from "@myoxus/core/modules/i18n";
import { GuardService } from "@myoxus/core/modules/permissions";
import {
  PublicUserService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import {
  configureDocumentReviewPlanningMutation,
  documentReviewPlanningQuery,
  DocumentReviewLifecycleState,
  DocumentReviewStatusTransitionOutcome,
  RecurrenceRelativeUnit,
  type DocumentReviewConnectionFragmentFragment,
  type DocumentReviewFragmentFragment,
  type DocumentReviewPlanningFieldsFragment,
  type DocumentReviewRenewalIntervalInput,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  AlertTriangleIcon,
  CheckCircle2Icon,
  CloseIcon,
  FileClockIcon,
  HistoryIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Button,
  Card,
  EmptyState,
  FormSelect,
  Group,
  Loading,
  MyoxusSegmentedControl,
  MyoxusText,
  Notice,
  NumberInput,
  Stack,
  Switch,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableRow,
  TimelineList,
  TimelineListItem,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { DocumentMetadataCacheService } from "./services/document-metadata-cache";
import type { CanonicalMetadataKey, DocumentMetadataModel } from "./types";
import { definitionMap } from "./utils";

const LEAD_PRESETS = ["7", "14", "30"] as const;

export interface DocumentReviewRequestPrefill {
  sourceDocumentId?: string | null;
  reviewerId?: string | null;
  destinationDatabaseId?: string | null;
  note?: string | null;
  autoTransitionStatus?: boolean;
  autoVersionOnApproval?: boolean;
  createHandoverTask?: boolean;
  previousReviewRunId?: string | null;
}

export interface DocumentReviewPanelProps {
  docId: string;
  docTitle?: string;
  model: DocumentMetadataModel;
  readonly?: boolean;
  onMetadataChanged: () => Promise<void>;
  onJumpToMetadataField?: (fieldKey: CanonicalMetadataKey) => void;
  onRequestReview?: (prefill?: DocumentReviewRequestPrefill) => void;
  onOpenHistory?: (
    selection: { snapshotId: string; versionId?: string | null },
    mode: HistoryMode,
  ) => void;
}

type RenewalChoice = "once" | "3m" | "6m" | "12m" | "custom";

interface PlanningDraft {
  enabled: boolean;
  leadPreset: "7" | "14" | "30" | "custom";
  leadDays: number | "";
  renewalChoice: RenewalChoice;
  customRenewal: DocumentReviewRenewalIntervalInput | null;
  renewValidUntil: boolean;
  destinationDatabaseId: string;
  reviewerOverrideId: string;
  autoTransitionStatus: boolean;
  autoVersionOnApproval: boolean;
  createHandoverTask: boolean;
}

function isValidLeadDays(value: number | ""): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= 1 &&
    value <= 90
  );
}

function renewalChoiceFromPlan(
  interval: DocumentReviewPlanningFieldsFragment["renewalInterval"],
): {
  choice: RenewalChoice;
  custom: DocumentReviewRenewalIntervalInput | null;
} {
  if (!interval) return { choice: "once", custom: null };
  if (interval.unit === RecurrenceRelativeUnit.Months) {
    if (interval.amount === 3) return { choice: "3m", custom: null };
    if (interval.amount === 6) return { choice: "6m", custom: null };
    if (interval.amount === 12) return { choice: "12m", custom: null };
  }
  return {
    choice: "custom",
    custom: { amount: interval.amount, unit: interval.unit },
  };
}

function renewalIntervalFromDraft(
  draft: PlanningDraft,
): DocumentReviewRenewalIntervalInput | null {
  if (draft.renewalChoice === "once") return null;
  if (draft.renewalChoice === "3m") {
    return { amount: 3, unit: RecurrenceRelativeUnit.Months };
  }
  if (draft.renewalChoice === "6m") {
    return { amount: 6, unit: RecurrenceRelativeUnit.Months };
  }
  if (draft.renewalChoice === "12m") {
    return { amount: 12, unit: RecurrenceRelativeUnit.Months };
  }
  return draft.customRenewal;
}

function localizedRenewalIntervalLabel(
  t: ReturnType<typeof useI18n>,
  interval: DocumentReviewRenewalIntervalInput,
): string {
  const singular = interval.amount === 1;
  switch (interval.unit) {
    case RecurrenceRelativeUnit.Days:
      return `${interval.amount} ${
        singular
          ? t["com.myoxus.recurrence.day"]()
          : t["com.myoxus.recurrence.days"]()
      }`;
    case RecurrenceRelativeUnit.Weeks:
      return `${interval.amount} ${
        singular
          ? t["com.myoxus.recurrence.week"]()
          : t["com.myoxus.recurrence.weeks"]()
      }`;
    case RecurrenceRelativeUnit.Months:
      return `${interval.amount} ${
        singular
          ? t["com.myoxus.recurrence.month"]()
          : t["com.myoxus.recurrence.months"]()
      }`;
  }
}

function draftFromPlan(
  plan: DocumentReviewPlanningFieldsFragment,
): PlanningDraft {
  const leadStr = String(plan.leadDays);
  const leadPreset = LEAD_PRESETS.includes(
    leadStr as (typeof LEAD_PRESETS)[number],
  )
    ? (leadStr as "7" | "14" | "30")
    : "custom";
  const { choice, custom } = renewalChoiceFromPlan(plan.renewalInterval);
  return {
    enabled: plan.enabled,
    leadPreset,
    leadDays: plan.leadDays,
    renewalChoice: choice,
    customRenewal: custom,
    renewValidUntil: plan.renewValidUntil,
    destinationDatabaseId: plan.destinationDatabaseId ?? "",
    reviewerOverrideId: plan.reviewerOverrideId ?? "",
    autoTransitionStatus: plan.autoTransitionStatus,
    autoVersionOnApproval: plan.autoVersionOnApproval,
    createHandoverTask: plan.createHandoverTask,
  };
}

function sameRenewal(
  left: DocumentReviewRenewalIntervalInput | null | undefined,
  right: DocumentReviewRenewalIntervalInput | null | undefined,
) {
  if (!left && !right) return true;
  if (!left || !right) return false;
  return left.amount === right.amount && left.unit === right.unit;
}

function isPlanningDirty(
  plan: DocumentReviewPlanningFieldsFragment | null,
  draft: PlanningDraft | null,
): boolean {
  if (!plan || !draft) return false;
  if (!plan.enabled && !draft.enabled) return false;
  return (
    draft.enabled !== plan.enabled ||
    draft.leadDays !== plan.leadDays ||
    !sameRenewal(renewalIntervalFromDraft(draft), plan.renewalInterval) ||
    draft.renewValidUntil !== plan.renewValidUntil ||
    (draft.destinationDatabaseId || null) !==
      (plan.destinationDatabaseId ?? null) ||
    (draft.reviewerOverrideId || null) !== (plan.reviewerOverrideId ?? null) ||
    draft.autoTransitionStatus !== plan.autoTransitionStatus ||
    draft.autoVersionOnApproval !== plan.autoVersionOnApproval ||
    draft.createHandoverTask !== plan.createHandoverTask
  );
}

function isAccessDenial(error: unknown): boolean {
  return ["forbidden", "missing"].includes(classifyDatabaseError(error));
}

function reviewTimelineIcon(state: DocumentReviewLifecycleState) {
  switch (state) {
    case DocumentReviewLifecycleState.Approved:
      return <CheckCircle2Icon />;
    case DocumentReviewLifecycleState.ChangesRequested:
    case DocumentReviewLifecycleState.Invalidated:
    case DocumentReviewLifecycleState.Expired:
    case DocumentReviewLifecycleState.Failed:
      return <AlertTriangleIcon />;
    case DocumentReviewLifecycleState.Stopped:
      return <CloseIcon />;
    default:
      return <FileClockIcon />;
  }
}

function planningBlockedReasonMessage(
  t: ReturnType<typeof useI18n>,
  reason: string | null | undefined,
): string {
  switch (reason) {
    case "documentUnavailable":
    case "reviewSourceUnavailable":
      return t["com.myoxus.document-review.planning.source-unavailable"]();
    case "reviewerUnavailable":
    case "reviewerSourceForbidden":
    case "reviewerDecisionUnavailable":
      return t["com.myoxus.document-review.planning.reviewer-unavailable"]();
    case "formalReviewUnavailable":
    case "formalReviewSourceUnavailable":
      return t["com.myoxus.document-review.planning.formal-unavailable"]();
    case "reviewDestinationUnavailable":
      return t["com.myoxus.document-review.planning.destination-unavailable"]();
    case "notEnabled":
      return t["com.myoxus.document-review.planning.disabled"]();
    case "missingDeadline":
      return t["com.myoxus.document-review.planning.missing-deadline"]();
    case "missingResponsible":
      return t["com.myoxus.document-review.planning.missing-responsible"]();
    case "previousReviewPending":
      return t["com.myoxus.document-review.planning.pending"]();
    case "cycleAlreadyAccepted":
      return t["com.myoxus.document-review.planning.accepted"]();
    case "reviewActorUnavailable":
      return t["com.myoxus.document-review.planning.actor-unavailable"]();
    case "validUntilPrecedesNextReview":
      return t[
        "com.myoxus.database.review.decision.outcome-valid-until-warning"
      ]();
    default:
      return t["com.myoxus.document-review.planning.unavailable"]();
  }
}

function isEditableMetadataField(
  model: DocumentMetadataModel,
  key: CanonicalMetadataKey,
  readonly: boolean,
): boolean {
  if (readonly) return false;
  const def = definitionMap(model.definitions).get(key);
  return Boolean(
    def?.enabled &&
    def.visibleInProperties &&
    def.editableBy !== "admin_only" &&
    !def.metadata?.computed,
  );
}

function ReviewMemberName({
  userId,
  members,
}: {
  userId: string | null | undefined;
  members: DocumentMetadataModel["lookup"]["workspaceMembers"];
}) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const publicUsers = owner.server?.scope.getOptional(PublicUserService);
  const member = useMemo(
    () => (userId ? members.find((item) => item.id === userId) : undefined),
    [members, userId],
  );
  const profile$ = useMemo(
    () => (userId && !member ? publicUsers?.publicUser$(userId) : undefined),
    [publicUsers, userId, member],
  );
  const profile = useLiveData(profile$);
  useEffect(() => {
    if (userId && !member && !profile) publicUsers?.revalidate(userId);
  }, [userId, member, profile, publicUsers]);

  if (!userId) return t["Unknown User"]();
  if (member?.name || member?.email) return member.name || member.email;
  if (profile?.removed) return t["Unknown User"]();
  if (profile?.name) return profile.name;
  return t["Member"]();
}

/**
 * Unified "Review & approval" tab inside `DocInfoDialog` (DRV10-10).
 * Combines the live review card / inline decision view, flat automatic review
 * planning settings (zero nested modals), and chronological `TimelineList`
 * review history with direct approved-version links.
 */
export function DocumentReviewPanel(props: DocumentReviewPanelProps) {
  const t = useI18n();
  const server = useLiveData(
    useServiceOptional(WorkspaceServerService)?.server$,
  );
  const account = useLiveData(server?.account$);
  const guardService = useServiceOptional(GuardService);
  if (!server || !account || !guardService) {
    return (
      <Notice tone="warning">
        {t["com.myoxus.database.review.menu.offline-unavailable"]()}
      </Notice>
    );
  }
  return (
    <DocumentReviewPanelOwner
      key={JSON.stringify([server.id, server.baseUrl, account.id, props.docId])}
      {...props}
    />
  );
}

function DocumentReviewPanelOwner({
  docId,
  model,
  readonly = false,
  onMetadataChanged,
  onJumpToMetadataField,
  onRequestReview,
  onOpenHistory,
}: DocumentReviewPanelProps) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const regional = useRegionalPreferences();
  const destinations = useTaskDestinations();
  const canCreateDoc = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });
  const canStart = Boolean(!readonly && canCreateDoc);
  const accountId = owner.account?.id ?? null;
  const serverReady = Boolean(
    owner.server && accountId && owner.availability.status === "available",
  );

  const [connection, setConnection] =
    useState<DocumentReviewConnectionFragmentFragment | null>(null);
  const [reviewsError, setReviewsError] = useState(false);
  const [plan, setPlan] = useState<DocumentReviewPlanningFieldsFragment | null>(
    null,
  );
  const [draft, setDraft] = useState<PlanningDraft | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [planError, setPlanError] = useState(false);
  const [decisionRunId, setDecisionRunId] = useState<string | null>(null);

  const aliveRef = useRef(true);
  const flightRef = useRef(false);
  const selfNotifyingRef = useRef(false);
  const sequenceRef = useRef(0);
  const lastSyncedModelRevisionRef = useRef<number | null>(null);
  const planRef = useRef<DocumentReviewPlanningFieldsFragment | null>(null);
  const draftRef = useRef<PlanningDraft | null>(null);
  planRef.current = plan;
  draftRef.current = draft;

  const invalidateLoads = useCallback(() => {
    sequenceRef.current += 1;
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const loadAll = useCallback(
    async ({
      preserveDirtyDraft = false,
    }: { preserveDirtyDraft?: boolean } = {}) => {
      if (!serverReady || !owner.server || !accountId) {
        setLoading(false);
        return;
      }
      const epoch = ++sequenceRef.current;
      setLoading(true);
      setReviewsError(false);
      setPlanError(false);
      try {
        const [reviewsResult, planResult] = await Promise.allSettled([
          fetchDocumentReviewsForDocument(
            {
              server: owner.server,
              accountId,
              workspaceId: owner.workspace.id,
            },
            docId,
            { limit: 20 },
          ),
          owner.server.gql({
            query: documentReviewPlanningQuery,
            variables: { workspaceId: owner.workspace.id, docId },
          }),
        ]);
        if (
          !aliveRef.current ||
          epoch !== sequenceRef.current ||
          owner.server.account$.value?.id !== accountId
        ) {
          return;
        }
        if (reviewsResult.status === "fulfilled") {
          setConnection(reviewsResult.value);
          setReviewsError(false);
        } else {
          if (isAccessDenial(reviewsResult.reason)) setConnection(null);
          setReviewsError(true);
        }
        if (planResult.status === "fulfilled") {
          const nextPlan = planResult.value.documentReviewPlanning;
          const keepDraft =
            preserveDirtyDraft &&
            isPlanningDirty(planRef.current, draftRef.current);
          setPlan(nextPlan);
          if (!keepDraft) setDraft(draftFromPlan(nextPlan));
          setPlanError(false);
        } else {
          if (isAccessDenial(planResult.reason)) {
            setPlan(null);
            setDraft(null);
          }
          setPlanError(true);
        }
      } finally {
        if (aliveRef.current && epoch === sequenceRef.current) {
          setLoading(false);
        }
      }
    },
    [serverReady, owner.server, owner.workspace.id, accountId, docId],
  );

  useEffect(() => {
    invalidateLoads();
    void loadAll({ preserveDirtyDraft: false });
    return () => {
      invalidateLoads();
    };
  }, [loadAll, invalidateLoads]);

  useEffect(() => {
    if (!serverReady) return;
    return subscribeDocumentReviewsChanged((event) => {
      if (selfNotifyingRef.current) return;
      if (
        event.workspaceId === owner.workspace.id &&
        (!event.docExternalId || event.docExternalId === docId)
      ) {
        void loadAll({ preserveDirtyDraft: true });
      }
    });
  }, [serverReady, owner.workspace.id, docId, loadAll]);

  // Keep expectedMetadataRevision and readiness aligned after external metadata edits.
  const modelMetadataRevision = model.metadata.metadataRevision;
  const planMetadataRevision = plan?.metadataRevision ?? null;
  useEffect(() => {
    if (
      !serverReady ||
      saving ||
      planMetadataRevision === null ||
      modelMetadataRevision <= planMetadataRevision ||
      lastSyncedModelRevisionRef.current === modelMetadataRevision
    ) {
      return;
    }
    lastSyncedModelRevisionRef.current = modelMetadataRevision;
    void loadAll({ preserveDirtyDraft: true });
  }, [
    serverReady,
    saving,
    planMetadataRevision,
    modelMetadataRevision,
    loadAll,
  ]);

  const currentReview = useMemo(() => {
    if (!connection) return null;
    if (
      connection.activeReview?.reviewState ===
      DocumentReviewLifecycleState.Pending
    ) {
      return connection.activeReview;
    }
    const newest = connection.items[0] ?? null;
    if (
      newest &&
      (newest.reviewState === DocumentReviewLifecycleState.Pending ||
        newest.reviewState === DocumentReviewLifecycleState.ChangesRequested ||
        newest.reviewState === DocumentReviewLifecycleState.Invalidated ||
        newest.reviewState === DocumentReviewLifecycleState.Expired)
    ) {
      return newest;
    }
    return null;
  }, [connection]);

  const decisionReview = useMemo(() => {
    if (!decisionRunId || !connection) return null;
    if (connection.activeReview?.run.id === decisionRunId) {
      return connection.activeReview;
    }
    return (
      connection.items.find((item) => item.run.id === decisionRunId) ?? null
    );
  }, [decisionRunId, connection]);

  const dirty = isPlanningDirty(plan, draft);
  const validLeadDays = draft
    ? !draft.enabled || isValidLeadDays(draft.leadDays)
    : false;

  const savePlanning = async () => {
    if (
      !owner.server ||
      !accountId ||
      !plan ||
      !draft ||
      !canStart ||
      flightRef.current ||
      (draft.enabled && !isValidLeadDays(draft.leadDays))
    ) {
      return;
    }
    const leadDaysToSave = isValidLeadDays(draft.leadDays)
      ? draft.leadDays
      : plan.leadDays;
    const renewalInterval = renewalIntervalFromDraft(draft);
    const epoch = ++sequenceRef.current;
    flightRef.current = true;
    setSaving(true);
    setPlanError(false);
    try {
      const response = await owner.server.gql({
        query: configureDocumentReviewPlanningMutation,
        variables: {
          workspaceId: owner.workspace.id,
          docId,
          enabled: draft.enabled,
          expectedMetadataRevision: plan.metadataRevision,
          leadDays: leadDaysToSave,
          renewalInterval,
          renewValidUntil:
            Boolean(model.state.validUntil) && Boolean(renewalInterval)
              ? draft.renewValidUntil
              : false,
          destinationDatabaseId: draft.destinationDatabaseId || null,
          reviewerOverrideId: draft.reviewerOverrideId || null,
          autoTransitionStatus: draft.autoTransitionStatus,
          autoVersionOnApproval: draft.autoVersionOnApproval,
          createHandoverTask: draft.createHandoverTask,
        },
      });
      if (
        !aliveRef.current ||
        epoch !== sequenceRef.current ||
        owner.server.account$.value?.id !== accountId
      ) {
        return;
      }
      const saved = response.configureDocumentReviewPlanning;
      setPlan(saved);
      setDraft(draftFromPlan(saved));
      selfNotifyingRef.current = true;
      try {
        notifyDocumentReviewsChanged(owner.workspace.id, docId);
      } finally {
        selfNotifyingRef.current = false;
      }
      await onMetadataChanged();
    } catch (error) {
      if (aliveRef.current && epoch === sequenceRef.current) {
        if (isAccessDenial(error)) {
          setPlan(null);
          setDraft(null);
        }
        setPlanError(true);
      }
    } finally {
      flightRef.current = false;
      if (aliveRef.current) {
        setSaving(false);
      }
    }
  };

  if (!serverReady) {
    return (
      <Notice tone="warning">
        {t["com.myoxus.database.review.menu.offline-unavailable"]()}
      </Notice>
    );
  }

  if (loading && !connection && !plan && !reviewsError && !planError) {
    return <Loading />;
  }

  const empty = t["com.myoxus.document-metadata.value.not-set"]();
  const formatPlanDate = (value: string | null | undefined) =>
    value && plan
      ? formatRegionalDateTime(value, { ...regional, timezone: plan.zone })
      : empty;

  const destinationOptions = [
    {
      value: "",
      label: t["com.myoxus.document-review.planning.destination-default"](),
    },
    ...destinations.readyDestinations.map((dest) => ({
      value: dest.databaseId,
      label: dest.workspaceTasks
        ? t["com.myoxus.database.tasks.workspace-tasks"]()
        : dest.title,
    })),
  ];
  if (
    draft?.destinationDatabaseId &&
    !destinationOptions.some(
      (option) => option.value === draft.destinationDatabaseId,
    )
  ) {
    destinationOptions.push({
      value: draft.destinationDatabaseId,
      label: destinations.isLoading
        ? t["Loading"]()
        : t["com.myoxus.database.review.request.options.destination"](),
    });
  }

  const reviewerOptions = [
    {
      value: "",
      label: t["com.myoxus.document-review.planning.reviewer-default"](),
    },
    ...model.lookup.workspaceMembers.map((member) => ({
      value: member.id,
      label: member.name || member.email || t["Member"](),
    })),
  ];
  if (
    draft?.reviewerOverrideId &&
    !reviewerOptions.some((option) => option.value === draft.reviewerOverrideId)
  ) {
    reviewerOptions.push({
      value: draft.reviewerOverrideId,
      label: t["Member"](),
    });
  }

  const renewalSegments: Array<{ value: RenewalChoice; label: string }> = [
    {
      value: "once",
      label: t["com.myoxus.document-review.planning.renewal-once"](),
    },
    {
      value: "3m",
      label: t["com.myoxus.document-review.planning.renewal-months"]({
        months: "3",
      }),
    },
    {
      value: "6m",
      label: t["com.myoxus.document-review.planning.renewal-months"]({
        months: "6",
      }),
    },
    {
      value: "12m",
      label: t["com.myoxus.document-review.planning.renewal-months"]({
        months: "12",
      }),
    },
  ];
  if (draft?.customRenewal) {
    renewalSegments.push({
      value: "custom",
      label: localizedRenewalIntervalLabel(t, draft.customRenewal),
    });
  }

  const buildResubmitPrefill = (
    source: DocumentReviewFragmentFragment,
  ): DocumentReviewRequestPrefill => ({
    sourceDocumentId: source.acceptedPlan.sourceDocumentId,
    reviewerId: source.reviewerId,
    destinationDatabaseId: source.acceptedPlan.destinationDatabaseId,
    note: source.note,
    autoTransitionStatus: source.autoTransitionStatus,
    autoVersionOnApproval: source.autoVersionOnApproval,
    createHandoverTask: source.createHandoverTask,
    previousReviewRunId: source.run.id,
  });

  const missingMetadataTarget: CanonicalMetadataKey | null = (() => {
    if (plan?.blockedReason === "missingDeadline") {
      if (isEditableMetadataField(model, "reviewDueAt", readonly)) {
        return "reviewDueAt";
      }
      if (isEditableMetadataField(model, "validUntil", readonly)) {
        return "validUntil";
      }
      return null;
    }
    if (plan?.blockedReason === "missingResponsible") {
      return isEditableMetadataField(model, "responsible", readonly)
        ? "responsible"
        : null;
    }
    return null;
  })();

  const resolveStatusLabel = (statusKey: string | null | undefined) => {
    if (!statusKey) return null;
    return (
      model.lookup.statusValues.find((status) => status.key === statusKey)
        ?.label ?? null
    );
  };

  const historyItems = connection?.items ?? [];

  return (
    <Stack gap="lg" data-testid="document-review-panel">
      <DocumentInfoSection
        testId="document-review-section-current"
        title={t["com.myoxus.document-review.panel.current-section"]()}
      >
        {reviewsError && !connection ? (
          <Notice tone="warning" data-testid="document-review-panel-load-error">
            <Group justify="space-between" align="center" wrap="wrap" gap="xs">
              <MyoxusText typographySlot="body-small">
                {t["com.myoxus.document-review.planning.failed"]()}
              </MyoxusText>
              <Button
                type="button"
                variant="secondary"
                size="xs"
                disabled={loading}
                onClick={() => void loadAll({ preserveDirtyDraft: true })}
              >
                {t["com.myoxus.document-metadata.action.refresh"]()}
              </Button>
            </Group>
          </Notice>
        ) : decisionReview ? (
          <Stack gap="sm">
            <Group justify="flex-start">
              <Button
                type="button"
                variant="secondary"
                size="sm"
                data-testid="document-review-panel-back"
                onClick={() => setDecisionRunId(null)}
              >
                {t["com.myoxus.backButton"]()}
              </Button>
            </Group>
            <DocumentReviewDecisionView
              runId={decisionReview.run.id}
              initialReview={decisionReview}
              variant="plain"
              showSource={false}
              onChanged={async () => {
                await loadAll({ preserveDirtyDraft: true });
                await onMetadataChanged();
              }}
              onOpenHistory={onOpenHistory}
              onRequestResubmit={
                onRequestReview
                  ? (source) => onRequestReview(buildResubmitPrefill(source))
                  : undefined
              }
            />
          </Stack>
        ) : currentReview ? (
          <Card
            padding="md"
            withBorder
            data-testid="document-review-panel-current-card"
          >
            <Stack gap="sm">
              <Group justify="space-between" wrap="wrap" gap="xs">
                <Badge
                  tone={documentReviewStateTone(currentReview.reviewState)}
                >
                  {documentReviewStateLabel(t, currentReview.reviewState)}
                </Badge>
                <MyoxusText tone="secondary" typographySlot="body-small">
                  {formatRegionalDateTime(
                    currentReview.acceptedPlan.deadlineAt,
                    {
                      ...regional,
                      timezone: currentReview.acceptedPlan.deadlineTimeZone,
                    },
                  )}
                </MyoxusText>
              </Group>
              <MyoxusText typographySlot="body-small">
                <ReviewMemberName
                  userId={currentReview.requesterId}
                  members={model.lookup.workspaceMembers}
                />{" "}
                →{" "}
                <ReviewMemberName
                  userId={currentReview.reviewerId}
                  members={model.lookup.workspaceMembers}
                />
              </MyoxusText>
              {currentReview.note || currentReview.reason ? (
                <MyoxusText
                  tone="secondary"
                  typographySlot="body-small"
                  lineClamp={2}
                >
                  {currentReview.reason || currentReview.note}
                </MyoxusText>
              ) : null}
              <Group gap="xs" wrap="wrap">
                {currentReview.reviewState ===
                DocumentReviewLifecycleState.Pending ? (
                  <Button
                    type="button"
                    variant={
                      currentReview.canApprove ||
                      currentReview.canRequestChanges
                        ? "primary"
                        : "secondary"
                    }
                    size="sm"
                    data-testid="document-review-panel-open-decision"
                    onClick={() => setDecisionRunId(currentReview.run.id)}
                  >
                    {currentReview.canApprove || currentReview.canRequestChanges
                      ? t["com.myoxus.database.review.banner.decide"]()
                      : t[
                          "com.myoxus.database.create.assistant.step.details"
                        ]()}
                  </Button>
                ) : (
                  <>
                    {canStart && onRequestReview ? (
                      <Button
                        type="button"
                        variant="primary"
                        size="sm"
                        data-testid="document-review-panel-resubmit"
                        onClick={() =>
                          onRequestReview(buildResubmitPrefill(currentReview))
                        }
                      >
                        {currentReview.reviewState ===
                        DocumentReviewLifecycleState.ChangesRequested
                          ? t["com.myoxus.database.review.decision.resubmit"]()
                          : t[
                              "com.myoxus.database.review.decision.restart-review"
                            ]()}
                      </Button>
                    ) : null}
                    <Button
                      type="button"
                      variant="secondary"
                      size="sm"
                      onClick={() => setDecisionRunId(currentReview.run.id)}
                    >
                      {t["com.myoxus.database.create.assistant.step.details"]()}
                    </Button>
                  </>
                )}
              </Group>
            </Stack>
          </Card>
        ) : (
          <EmptyState
            icon={<FileClockIcon />}
            title={t["com.myoxus.document-review.panel.empty-title"]()}
            description={t[
              "com.myoxus.document-review.panel.empty-description"
            ]()}
            cta={
              canStart && onRequestReview ? (
                <Button
                  type="button"
                  variant="primary"
                  size="sm"
                  data-testid="document-review-panel-request-btn"
                  onClick={() => onRequestReview()}
                >
                  {t["com.myoxus.database.review.request.submit"]()}
                </Button>
              ) : undefined
            }
          />
        )}
      </DocumentInfoSection>

      <DocumentInfoSection
        testId="document-review-section-planning"
        title={t["com.myoxus.document-review.planning.title"]()}
      >
        <Stack gap="md">
          {planError ? (
            <Notice tone="warning">
              <Group
                justify="space-between"
                align="center"
                wrap="wrap"
                gap="xs"
              >
                <MyoxusText typographySlot="body-small">
                  {t["com.myoxus.document-review.planning.failed"]()}
                </MyoxusText>
                {!plan ? (
                  <Button
                    type="button"
                    variant="secondary"
                    size="xs"
                    disabled={loading}
                    onClick={() => void loadAll({ preserveDirtyDraft: false })}
                  >
                    {t["com.myoxus.document-metadata.action.refresh"]()}
                  </Button>
                ) : null}
              </Group>
            </Notice>
          ) : null}
          {plan && draft ? (
            <>
              <Switch
                checked={draft.enabled}
                disabled={!canStart || saving}
                data-testid="document-review-planning-enable"
                onChange={(checked) =>
                  setDraft((prev) =>
                    prev ? { ...prev, enabled: checked } : prev,
                  )
                }
              >
                {t["com.myoxus.document-review.planning.enable"]()}
              </Switch>

              {!planError ? (
                <Notice
                  tone={plan.ready && !dirty ? "info" : "warning"}
                  data-testid="document-review-planning-status"
                >
                  <Group
                    justify="space-between"
                    align="center"
                    wrap="wrap"
                    gap="xs"
                  >
                    <MyoxusText typographySlot="body-small">
                      {dirty
                        ? t["com.myoxus.document-review.planning.draft"]()
                        : plan.ready
                          ? t["com.myoxus.document-review.planning.ready"]()
                          : planningBlockedReasonMessage(t, plan.blockedReason)}
                    </MyoxusText>
                    {!dirty &&
                    missingMetadataTarget &&
                    onJumpToMetadataField ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="xs"
                        data-testid="document-review-planning-jump-metadata"
                        onClick={() =>
                          onJumpToMetadataField(missingMetadataTarget)
                        }
                      >
                        {t[
                          "com.myoxus.document-review.planning.set-in-metadata"
                        ]()}
                      </Button>
                    ) : null}
                  </Group>
                </Notice>
              ) : null}

              {draft.enabled ? (
                <Stack gap="sm">
                  <Stack gap="xs">
                    <MyoxusText tone="secondary" typographySlot="label-compact">
                      {t["com.myoxus.document-review.planning.lead"]()}
                    </MyoxusText>
                    <MyoxusSegmentedControl
                      layout="fluid"
                      disabled={!canStart || saving}
                      testId="document-review-planning-lead-presets"
                      value={draft.leadPreset}
                      data={[
                        ...LEAD_PRESETS.map((days) => ({
                          value: days,
                          label: t[
                            "com.myoxus.document-review.planning.lead-preset"
                          ]({ days }),
                        })),
                        {
                          value: "custom",
                          label: t["com.myoxus.database.reminder.custom"](),
                        },
                      ]}
                      onChange={(value) => {
                        const preset = value as PlanningDraft["leadPreset"];
                        setDraft((prev) =>
                          prev
                            ? {
                                ...prev,
                                leadPreset: preset,
                                leadDays:
                                  preset === "custom"
                                    ? isValidLeadDays(prev.leadDays)
                                      ? prev.leadDays
                                      : plan.leadDays
                                    : Number(preset),
                              }
                            : prev,
                        );
                      }}
                    />
                    {draft.leadPreset === "custom" ? (
                      <NumberInput
                        aria-label={t[
                          "com.myoxus.document-review.planning.lead-custom-days"
                        ]()}
                        label={t[
                          "com.myoxus.document-review.planning.lead-custom-days"
                        ]()}
                        min={1}
                        max={90}
                        allowDecimal={false}
                        disabled={!canStart || saving}
                        value={draft.leadDays}
                        onChange={(value) => {
                          if (value === "") {
                            setDraft((prev) =>
                              prev ? { ...prev, leadDays: "" } : prev,
                            );
                            return;
                          }
                          const numeric =
                            typeof value === "number" ? value : Number(value);
                          if (Number.isFinite(numeric)) {
                            setDraft((prev) =>
                              prev ? { ...prev, leadDays: numeric } : prev,
                            );
                          }
                        }}
                      />
                    ) : null}
                  </Stack>

                  <Stack gap="xs">
                    <MyoxusText tone="secondary" typographySlot="label-compact">
                      {t["com.myoxus.document-review.planning.renewal-label"]()}
                    </MyoxusText>
                    <MyoxusSegmentedControl
                      layout="fluid"
                      disabled={!canStart || saving}
                      testId="document-review-planning-renewal"
                      value={draft.renewalChoice}
                      data={renewalSegments}
                      onChange={(value) => {
                        const nextChoice = value as RenewalChoice;
                        setDraft((prev) =>
                          prev
                            ? {
                                ...prev,
                                renewalChoice: nextChoice,
                                renewValidUntil:
                                  nextChoice === "once"
                                    ? false
                                    : prev.renewValidUntil,
                              }
                            : prev,
                        );
                      }}
                    />
                  </Stack>

                  {model.state.validUntil && draft.renewalChoice !== "once" ? (
                    <Switch
                      checked={draft.renewValidUntil}
                      disabled={!canStart || saving}
                      data-testid="document-review-planning-renew-valid-until"
                      onChange={(checked) =>
                        setDraft((prev) =>
                          prev ? { ...prev, renewValidUntil: checked } : prev,
                        )
                      }
                    >
                      {t[
                        "com.myoxus.document-review.planning.renew-valid-until"
                      ]()}
                    </Switch>
                  ) : null}

                  <FormSelect
                    label={t[
                      "com.myoxus.database.review.request.options.destination"
                    ]()}
                    data={destinationOptions}
                    value={draft.destinationDatabaseId}
                    disabled={!canStart || saving}
                    allowDeselect={false}
                    onChange={(value) =>
                      setDraft((prev) =>
                        prev ? { ...prev, destinationDatabaseId: value } : prev,
                      )
                    }
                  />

                  <FormSelect
                    label={t[
                      "com.myoxus.document-review.planning.reviewer-override"
                    ]()}
                    data={reviewerOptions}
                    value={draft.reviewerOverrideId}
                    disabled={!canStart || saving}
                    searchable
                    allowDeselect={false}
                    onChange={(value) =>
                      setDraft((prev) =>
                        prev ? { ...prev, reviewerOverrideId: value } : prev,
                      )
                    }
                  />

                  <Stack gap="xs">
                    <Switch
                      checked={draft.autoTransitionStatus}
                      disabled={!canStart || saving}
                      onChange={(checked) =>
                        setDraft((prev) =>
                          prev
                            ? { ...prev, autoTransitionStatus: checked }
                            : prev,
                        )
                      }
                    >
                      {t[
                        "com.myoxus.database.review.request.options.auto-status"
                      ]()}
                    </Switch>
                    <Switch
                      checked={draft.autoVersionOnApproval}
                      disabled={!canStart || saving}
                      onChange={(checked) =>
                        setDraft((prev) =>
                          prev
                            ? { ...prev, autoVersionOnApproval: checked }
                            : prev,
                        )
                      }
                    >
                      {t[
                        "com.myoxus.database.review.request.options.auto-version"
                      ]()}
                    </Switch>
                    <Switch
                      checked={draft.createHandoverTask}
                      disabled={!canStart || saving}
                      onChange={(checked) =>
                        setDraft((prev) =>
                          prev
                            ? { ...prev, createHandoverTask: checked }
                            : prev,
                        )
                      }
                    >
                      {t[
                        "com.myoxus.database.review.request.options.handover-task"
                      ]()}
                    </Switch>
                  </Stack>
                </Stack>
              ) : null}

              <Table withRowBorders>
                <TableBody>
                  <TableRow>
                    <TableHead scope="row">
                      <MyoxusText
                        tone="secondary"
                        typographySlot="label-compact"
                      >
                        {t[
                          "com.myoxus.document-review.planning.source-deadline"
                        ]()}
                      </MyoxusText>
                    </TableHead>
                    <TableCell>
                      <MyoxusText typographySlot="body-small">
                        {formatPlanDate(plan.sourceDeadline)}
                      </MyoxusText>
                    </TableCell>
                  </TableRow>
                  <TableRow>
                    <TableHead scope="row">
                      <MyoxusText
                        tone="secondary"
                        typographySlot="label-compact"
                      >
                        {t["com.myoxus.document-review.planning.next-start"]()}
                      </MyoxusText>
                    </TableHead>
                    <TableCell>
                      <MyoxusText typographySlot="body-small">
                        {formatPlanDate(plan.nextStart)}
                      </MyoxusText>
                    </TableCell>
                  </TableRow>
                  {plan.processDeadline ? (
                    <TableRow>
                      <TableHead scope="row">
                        <MyoxusText
                          tone="secondary"
                          typographySlot="label-compact"
                        >
                          {t[
                            "com.myoxus.document-review.planning.process-deadline"
                          ]()}
                        </MyoxusText>
                      </TableHead>
                      <TableCell>
                        <MyoxusText typographySlot="body-small">
                          {formatPlanDate(plan.processDeadline)}
                        </MyoxusText>
                      </TableCell>
                    </TableRow>
                  ) : null}
                </TableBody>
              </Table>

              <MyoxusText tone="secondary" typographySlot="body-small">
                {t["com.myoxus.common.timezone.value"]({ timeZone: plan.zone })}
              </MyoxusText>

              {canStart ? (
                <Group gap="xs" wrap="wrap">
                  <Button
                    type="button"
                    variant="primary"
                    size="sm"
                    loading={saving}
                    disabled={!dirty || !validLeadDays || saving}
                    data-testid="document-review-planning-save"
                    onClick={() => void savePlanning()}
                  >
                    {t.Save()}
                  </Button>
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    disabled={saving || loading}
                    onClick={() => void loadAll({ preserveDirtyDraft: false })}
                  >
                    {t["com.myoxus.document-metadata.action.refresh"]()}
                  </Button>
                </Group>
              ) : null}
            </>
          ) : null}
        </Stack>
      </DocumentInfoSection>

      <DocumentInfoSection
        testId="document-review-section-history"
        title={t["com.myoxus.document-review.panel.history-section"]()}
      >
        {reviewsError && !connection ? (
          <MyoxusText tone="secondary" typographySlot="body-small">
            {t["com.myoxus.document-review.planning.failed"]()}
          </MyoxusText>
        ) : historyItems.length === 0 ? (
          <MyoxusText tone="secondary" typographySlot="body-small">
            {t["com.myoxus.document-review.panel.history-empty"]()}
          </MyoxusText>
        ) : (
          <TimelineList data-testid="document-review-history-timeline">
            {historyItems.map((item) => {
              const outcomes = item.automationOutcomes;
              const decisionTransitioned =
                outcomes?.decisionStatusOutcome ===
                DocumentReviewStatusTransitionOutcome.Transitioned;
              const startTransitioned =
                outcomes?.startStatusOutcome ===
                DocumentReviewStatusTransitionOutcome.Transitioned;
              const statusUpdated = decisionTransitioned || startTransitioned;
              const transitionedStatusLabel = resolveStatusLabel(
                decisionTransitioned
                  ? outcomes?.decisionStatusKey
                  : outcomes?.startStatusKey,
              );
              const timestamp = item.decidedAt ?? item.createdAt;
              const comment = item.approvalNote || item.reason || item.note;
              const hasVersionLink = Boolean(
                item.approvedVersionId &&
                item.approvedVersionHistoryId &&
                item.approvedVersionLabel &&
                onOpenHistory,
              );
              const hasMetaRow = Boolean(
                statusUpdated ||
                outcomes?.renewedReviewDueAt ||
                outcomes?.validUntilPrecedesNextReview ||
                outcomes?.handoverTaskSkipped ||
                hasVersionLink,
              );
              return (
                <TimelineListItem
                  key={item.run.id}
                  bullet={reviewTimelineIcon(item.reviewState)}
                  title={
                    <Group gap="xs" wrap="wrap" align="center">
                      <Badge tone={documentReviewStateTone(item.reviewState)}>
                        {documentReviewStateLabel(t, item.reviewState)}
                      </Badge>
                      <MyoxusText tone="secondary" typographySlot="body-small">
                        {formatRegionalDateTime(timestamp, regional)}
                      </MyoxusText>
                    </Group>
                  }
                >
                  <Stack gap="xs">
                    <MyoxusText typographySlot="body-small">
                      <ReviewMemberName
                        userId={item.requesterId}
                        members={model.lookup.workspaceMembers}
                      />{" "}
                      →{" "}
                      <ReviewMemberName
                        userId={item.reviewerId}
                        members={model.lookup.workspaceMembers}
                      />
                    </MyoxusText>
                    {comment ? (
                      <MyoxusText tone="secondary" typographySlot="body-small">
                        {comment}
                      </MyoxusText>
                    ) : null}
                    {hasMetaRow ? (
                      <Group gap="xs" wrap="wrap">
                        {statusUpdated ? (
                          <Badge tone="neutral">
                            {transitionedStatusLabel
                              ? t[
                                  "com.myoxus.database.review.decision.outcome-status"
                                ]({ status: transitionedStatusLabel })
                              : t[
                                  "com.myoxus.database.review.decision.outcome-status-updated"
                                ]()}
                          </Badge>
                        ) : null}
                        {outcomes?.renewedReviewDueAt ? (
                          <Badge tone="neutral">
                            {t[
                              "com.myoxus.database.review.decision.outcome-renewed"
                            ]({
                              date: formatRegionalDateTime(
                                outcomes.renewedReviewDueAt,
                                regional,
                              ),
                            })}
                          </Badge>
                        ) : null}
                        {outcomes?.validUntilPrecedesNextReview ? (
                          <Badge tone="warning">
                            {t[
                              "com.myoxus.database.review.decision.outcome-valid-until-warning"
                            ]()}
                          </Badge>
                        ) : null}
                        {outcomes?.handoverTaskSkipped ? (
                          <Badge tone="neutral">
                            {t[
                              "com.myoxus.database.review.decision.outcome-handover-skipped"
                            ]()}
                          </Badge>
                        ) : null}
                        {hasVersionLink ? (
                          <Button
                            type="button"
                            variant="secondary"
                            size="xs"
                            prefix={<HistoryIcon />}
                            data-testid={`document-review-history-version-${item.run.id}`}
                            onClick={() =>
                              onOpenHistory?.(
                                {
                                  snapshotId: item.approvedVersionHistoryId!,
                                  versionId: item.approvedVersionId,
                                },
                                "preview",
                              )
                            }
                          >
                            {t[
                              "com.myoxus.database.review.decision.open-version"
                            ]({
                              version: item.approvedVersionLabel!,
                            })}
                          </Button>
                        ) : null}
                      </Group>
                    ) : null}
                  </Stack>
                </TimelineListItem>
              );
            })}
          </TimelineList>
        )}
      </DocumentInfoSection>
    </Stack>
  );
}

/**
 * Compact "Review & approval" summary card rendered inside the right document
 * sidebar (`DocumentInfoToolBody`). Launches either `DocumentReviewRequestModal`
 * directly or `DocInfoDialog` straight onto the `review` tab without crowding.
 */
export function DocumentReviewSidebarCard(props: {
  docId: string;
  docTitle: string;
  readonly?: boolean;
}) {
  const server = useLiveData(
    useServiceOptional(WorkspaceServerService)?.server$,
  );
  const account = useLiveData(server?.account$);
  const guardService = useServiceOptional(GuardService);
  if (!server || !account || !guardService) return null;
  return (
    <DocumentReviewSidebarCardOwner
      key={JSON.stringify([server.id, server.baseUrl, account.id, props.docId])}
      {...props}
    />
  );
}

function DocumentReviewSidebarCardOwner({
  docId,
  docTitle,
  readonly = false,
}: {
  docId: string;
  docTitle: string;
  readonly?: boolean;
}) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const dialogs = useServiceOptional(WorkspaceDialogService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const metadataCache = useServiceOptional(DocumentMetadataCacheService);
  const canCreateDoc = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });
  const canStart = Boolean(!readonly && canCreateDoc);
  const accountId = owner.account?.id ?? null;
  const serverReady = Boolean(
    owner.server && accountId && owner.availability.status === "available",
  );

  const [reviewsLoaded, setReviewsLoaded] = useState(false);
  const [activeState, setActiveState] =
    useState<DocumentReviewLifecycleState | null>(null);
  const [planningState, setPlanningState] = useState<
    "ready" | "blocked" | "off" | null
  >(null);
  const [requestOpen, setRequestOpen] = useState(false);
  const requestBtnRef = useRef<HTMLButtonElement>(null);
  const detailsBtnRef = useRef<HTMLButtonElement>(null);
  const aliveRef = useRef(true);
  const sequenceRef = useRef(0);
  const invalidateLoads = useCallback(() => {
    sequenceRef.current += 1;
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!requestOpen || !workbench) return;
    const origin = workbench.location$.value;
    const sub = workbench.location$.subscribe((location) => {
      if (
        location.pathname !== origin.pathname ||
        location.search !== origin.search
      ) {
        setRequestOpen(false);
      }
    });
    return () => sub.unsubscribe();
  }, [requestOpen, workbench]);

  const loadSummary = useCallback(async () => {
    if (!serverReady || !owner.server || !accountId) return;
    const epoch = ++sequenceRef.current;
    const [reviewsResult, planResult] = await Promise.allSettled([
      fetchDocumentReviewsForDocument(
        { server: owner.server, accountId, workspaceId: owner.workspace.id },
        docId,
        { limit: 1 },
      ),
      owner.server.gql({
        query: documentReviewPlanningQuery,
        variables: { workspaceId: owner.workspace.id, docId },
      }),
    ]);
    if (
      !aliveRef.current ||
      epoch !== sequenceRef.current ||
      owner.server.account$.value?.id !== accountId
    ) {
      return;
    }
    if (reviewsResult.status === "fulfilled") {
      const conn = reviewsResult.value;
      const relevant =
        conn.activeReview?.reviewState === DocumentReviewLifecycleState.Pending
          ? conn.activeReview
          : (conn.items[0] ?? null);
      setActiveState(relevant?.reviewState ?? null);
      setReviewsLoaded(true);
    } else if (isAccessDenial(reviewsResult.reason)) {
      setActiveState(null);
      setReviewsLoaded(false);
    }
    if (planResult.status === "fulfilled") {
      const plan = planResult.value.documentReviewPlanning;
      setPlanningState(
        !plan.enabled ? "off" : plan.ready ? "ready" : "blocked",
      );
    } else if (isAccessDenial(planResult.reason)) {
      setPlanningState(null);
    }
  }, [serverReady, owner.server, owner.workspace.id, accountId, docId]);

  useEffect(() => {
    invalidateLoads();
    void loadSummary();
    return () => {
      invalidateLoads();
    };
  }, [loadSummary, invalidateLoads]);

  useEffect(() => {
    if (!serverReady) return;
    return subscribeDocumentReviewsChanged((event) => {
      if (
        event.workspaceId === owner.workspace.id &&
        (!event.docExternalId || event.docExternalId === docId)
      ) {
        void loadSummary();
      }
    });
  }, [serverReady, owner.workspace.id, docId, loadSummary]);

  if (!serverReady) return null;

  const isPending = activeState === DocumentReviewLifecycleState.Pending;

  return (
    <>
      <Card
        padding="sm"
        withBorder
        data-testid="document-review-sidebar-card"
        data-myoxus-ui-role="document-review-sidebar-card"
      >
        <Stack gap="xs">
          <Group gap="xs" wrap="nowrap" align="center">
            <FileClockIcon aria-hidden="true" />
            <MyoxusText typographySlot="label">
              {t["com.myoxus.document-review.panel.tab"]()}
            </MyoxusText>
          </Group>
          {reviewsLoaded || planningState ? (
            <Group gap="xs" wrap="wrap">
              {reviewsLoaded ? (
                activeState ? (
                  <Badge tone={documentReviewStateTone(activeState)}>
                    {documentReviewStateLabel(t, activeState)}
                  </Badge>
                ) : (
                  <Badge tone="neutral">
                    {t["com.myoxus.document-review.panel.empty-title"]()}
                  </Badge>
                )
              ) : null}
              {planningState ? (
                <Badge
                  tone={
                    planningState === "ready"
                      ? "success"
                      : planningState === "blocked"
                        ? "warning"
                        : "neutral"
                  }
                >
                  {planningState === "ready"
                    ? t["com.myoxus.document-review.sidebar.planning-enabled"]()
                    : planningState === "blocked"
                      ? t[
                          "com.myoxus.document-review.sidebar.planning-blocked"
                        ]()
                      : t["com.myoxus.document-review.sidebar.planning-off"]()}
                </Badge>
              ) : null}
            </Group>
          ) : null}
          <Group gap="xs" wrap="wrap">
            {reviewsLoaded && !isPending && canStart ? (
              <Button
                ref={requestBtnRef}
                type="button"
                variant="primary"
                size="xs"
                data-testid="document-review-sidebar-request"
                onClick={() => setRequestOpen(true)}
              >
                {t["com.myoxus.database.review.request.submit"]()}
              </Button>
            ) : null}
            {dialogs ? (
              <Button
                ref={detailsBtnRef}
                type="button"
                variant={isPending || !canStart ? "primary" : "secondary"}
                size="xs"
                data-testid="document-review-sidebar-open-details"
                onClick={() =>
                  dialogs.open("doc-info", {
                    docId,
                    readonly,
                    initialTab: "review",
                    returnFocusRef: detailsBtnRef,
                  })
                }
              >
                {t["com.myoxus.document-review.sidebar.open-details"]()}
              </Button>
            ) : null}
          </Group>
        </Stack>
      </Card>

      <DocumentReviewRequestModal
        open={requestOpen}
        onOpenChange={setRequestOpen}
        initialDocument={{ externalId: docId, title: docTitle }}
        lockDocument
        onCreated={() => {
          void metadataCache
            ?.hydrateModel(docId, { refresh: true })
            .catch(() => undefined);
          metadataCache?.invalidateIndex();
        }}
        returnFocusRef={isPending ? detailsBtnRef : requestBtnRef}
      />
    </>
  );
}
