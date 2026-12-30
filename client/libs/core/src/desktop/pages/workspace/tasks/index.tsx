// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  resolveTaskPriorityColorRole,
  taskOptionDisplayName,
  tryTaskOptionDisplayName,
} from "@myoxus/core/modules/database/presentation/task-labels";
import {
  ContextDocumentAssistance,
  ContextDocumentAssistanceSubmenu,
} from "@myoxus/core/modules/database/assistance/context-documents";
import {
  DocumentReviewHub,
  usePendingDocumentReviewCount,
} from "@myoxus/core/modules/database/assistance/document-review-hub";
import { DocumentReviewRequestModal } from "@myoxus/core/modules/database/assistance/document-review-request-modal";
import { taskAssistanceDestination } from "@myoxus/core/modules/database/assistance/task-container-target";
import { DatabaseWorkbenchContextSurface } from "@myoxus/core/modules/database/workbench-context";
import { DatabaseAutomationsPanel } from "@myoxus/core/modules/database/workbench-context/database-automations";
import {
  PublicUserService,
  UserPreferencesService,
} from "@myoxus/core/modules/server";
import { AssistancePreference } from "@myoxus/core/modules/server/views/assistance-preference";
import { TaskCoverageNotice } from "@myoxus/core/modules/database/tasks/managed-feedback";

import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { classifyDatabaseError } from "@myoxus/core/modules/database/route-state";
import { presentTaskDue } from "@myoxus/core/modules/database/tasks/due";
import { TaskBlockerIndicator } from "@myoxus/core/modules/database/tasks/task-blocker-indicator";
import { TaskRowActionMenu } from "@myoxus/core/modules/database/tasks/task-row-action-menu";
import { TaskStatusPill } from "@myoxus/core/modules/database/tasks/task-status-pill";
import {
  TaskKanban,
  taskCardId,
} from "@myoxus/core/modules/database/tasks/task-kanban";
import { useWorkspaceTaskBoard } from "@myoxus/core/modules/database/tasks/use-workspace-task-board";
import {
  useTaskDestinations,
  useTaskIdentity,
  useWorkspaceTasks,
} from "@myoxus/core/modules/database/tasks/use-workspace-tasks";
import {
  consumeTaskCreationIntent,
  taskCreationReturnRoute,
  taskHomeReturnIntent,
  type TaskCreationOrigin,
} from "@myoxus/core/modules/database/tasks/creation-intent";
import { NewTaskModal } from "@myoxus/core/modules/database/tasks/new-task-modal";
import { TaskQuickAddBar } from "@myoxus/core/modules/database/tasks/task-quick-add";
import type { CreatedTask } from "@myoxus/core/modules/database/tasks/use-create-task";
import {
  TaskDetailNavigationContext,
  useTaskDetailNavigation,
} from "@myoxus/core/modules/database/row-detail/task-navigation";
import { TaskDetail } from "@myoxus/core/modules/database/tasks/task-detail";
import { TaskRecurrenceManager } from "@myoxus/core/modules/recurrence/task-recurrence-manager";
import { inferOpenMode } from "@myoxus/core/utils";
import { useTaskDueAction } from "@myoxus/core/modules/database/tasks/use-task-due-action";
import { useTaskRowLifecycleAction } from "@myoxus/core/modules/database/tasks/use-task-row-lifecycle-action";
import { useTaskStatusAction } from "@myoxus/core/modules/database/tasks/use-task-status-action";
import { DatabaseConflictProvider } from "@myoxus/core/modules/database/presence";
import { GuardService } from "@myoxus/core/modules/permissions";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import {
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchService,
  WorkbenchLink,
  ViewService,
  ViewContextSurface,
  WorkbenchToolLayoutBinding,
  useIsActiveView,
} from "@myoxus/core/modules/workbench";
import {
  AssistantGroupRole,
  AssistantActionKind,
  AssistantContext,
  AssistantControlKind,
  AssistantTaskSummaryValue,
  AssistantTaskFilter,
  AssistantInputTarget,
  DatabaseTaskScope,
  DatabaseTaskLifecycle,
  DatabaseTaskDuePreset,
  DatabaseTaskSort,
  DatabaseStatusGroup,
  DocumentReviewTaskRole,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  AllDocsListViewIcon,
  CloseIcon,
  DatabaseKanbanViewIcon,
  FileClockIcon,
  LayersIcon,
  ListChecksIcon,
  PlusIcon,
  RefreshCwIcon,
  ZapIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Avatar,
  AvatarStack,
  WorkbenchContextScrollRoot,
  Checkbox,
  Button,
  EmptyState,
  FilterBar,
  FilterChip,
  FilterChipSegment,
  IconButton,
  ListPaginationBar,
  ListViewToolbar,
  MenuOptionButton,
  MenuOptionGroup,
  MenuSeparator,
  MenuSectionLabel,
  Group,
  Badge,
  Box,
  HeaderMenuButton,
  Loading,
  MenuPanel,
  MenuItem,
  MyoxusSegmentedControl,
  MyoxusText,
  Notice,
  notify,
  PageContentRail,
  SearchInput,
  Scrollable,
  Select,
  Stack,
  SurfaceList,
  SurfaceListHeader,
  SurfaceListHeaderTitle,
  SurfaceListItem,
  ThemedImg,
  Tooltip,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitle,
  ViewSwitcher,
  useHotkeys,
} from "@myoxus/ui-facade";
import { type KanbanBoardProps } from "@myoxus/ui-facade/data-views";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useAssistantPresentation } from "@myoxus/core/modules/database/presentation/use-assistant-presentation";
import {
  taskInventoryDisplay,
  taskInventoryPresentation,
} from "@myoxus/core/modules/database/presentation/task-inventory";
import {
  assistantText,
  assistantVisible,
} from "@myoxus/core/modules/database/presentation/values";
import { useSearchParams } from "react-router";

import { TaskFilterPopover } from "./task-filter-popover";

const TASK_VIEW_FAMILIES = ["database"] as const;

function TaskAssigneeAvatar({
  userId,
  name,
}: {
  userId: string;
  name: string;
}) {
  const publicUsers = useService(PublicUserService);
  const profile = useLiveData(publicUsers.publicUser$(userId));
  useEffect(() => {
    if (userId) publicUsers.revalidate(userId);
  }, [publicUsers, userId]);
  const avatarUrl =
    profile && !("removed" in profile && profile.removed)
      ? profile.avatarUrl
      : undefined;
  const resolvedName =
    (profile && !("removed" in profile && profile.removed) && profile.name) ||
    name;
  return (
    <Avatar
      name={resolvedName}
      url={avatarUrl}
      size="xs"
      avatarTooltipOptions={{ content: resolvedName }}
    />
  );
}

function TasksPage() {
  const t = useI18n();
  const assistanceOwner = useTaskIdentity();
  const workbench = useService(WorkbenchService).workbench;
  const view = useService(ViewService).view;
  const isActiveView = useIsActiveView();
  const toolLayout = useLiveData(view.toolLayout$);
  const canCreate = useLiveData(
    useService(GuardService).can$("Workspace_CreateDoc"),
  );
  const [params] = useSearchParams();
  const viewMode =
    params.get("view") === "kanban"
      ? "kanban"
      : params.get("view") === "reviews"
        ? "reviews"
        : "list";
  const kanban = viewMode === "kanban";
  const reviewsView = viewMode === "reviews";
  const [boardFocus, setBoardFocus] =
    useState<KanbanBoardProps["focusRequest"]>();
  const inventoryScroll = useRef<HTMLDivElement>(null);
  const scrollPositions = useRef({ list: 0, kanban: 0, reviews: 0 });
  useEffect(() => {
    if (inventoryScroll.current)
      inventoryScroll.current.scrollTop = scrollPositions.current[viewMode];
  }, [viewMode]);
  const publicUserService = useService(PublicUserService);
  const assigneeId = params.get("assigneeId");
  const assignee = useLiveData(publicUserService.publicUser$(assigneeId ?? ""));
  useEffect(() => {
    // A filter's selected person remains identifiable even with no matching rows.
    if (assigneeId) publicUserService.revalidate(assigneeId);
  }, [assigneeId, publicUserService]);
  const setParams = useCallback(
    (next: URLSearchParams) => {
      const query = next.toString();
      view.replace({
        ...view.location$.value,
        pathname: "/tasks",
        search: query ? `?${query}` : "",
      });
    },
    [view],
  );
  const presentation = useAssistantPresentation(AssistantContext.TaskInventory);
  const descriptor = presentation.descriptor;
  const configured = taskInventoryPresentation(descriptor, {
    [AssistantInputTarget.TaskScope]: params.get("scope"),
    [AssistantInputTarget.TaskLifecycle]: params.get("lifecycle"),
  });
  const defaults = taskInventoryPresentation(descriptor, {});
  const display = taskInventoryDisplay(
    params.getAll("display"),
    params.get("group"),
  );
  const controls = configured.controls;
  const filters = controls
    .filter(
      (control) =>
        control.kind === AssistantControlKind.TaskFilter && control.filter,
    )
    .map((control) => control.filter!);
  const filterKey = filters.join(",");
  const activeFilters = useMemo(
    () => new Set(filterKey.split(",")),
    [filterKey],
  );
  const actions =
    descriptor?.presentation.steps
      .flatMap((step) => step.actions)
      .filter((action) =>
        assistantVisible(action.visibleWhen, configured.answers),
      ) ?? [];
  const allowsCreate = actions.some(
    (action) => action.action === AssistantActionKind.CreateTask,
  );
  const nativeChoice = <T extends string>(
    values: T[],
    choice: string | null | undefined,
  ) => values.find((value) => value.toLowerCase() === choice?.toLowerCase());
  const sourceChoices = <T extends string>(
    target: AssistantInputTarget,
    values: T[],
    testId: string,
  ) => {
    const input = descriptor?.inputs.find((input) => input.target === target);
    return (
      input?.choices.flatMap((choice) => {
        const value = nativeChoice(
          values,
          choice.value.choice ?? choice.value.text,
        );
        return value
          ? [
              {
                value,
                label: assistantText(choice.label, t.language),
                testId: `${testId}-${value.toLowerCase()}`,
              },
            ]
          : [];
      }) ?? []
    );
  };
  const scope = nativeChoice(
    Object.values(DatabaseTaskScope),
    configured.value(AssistantInputTarget.TaskScope),
  );
  const defaultScope = nativeChoice(
    Object.values(DatabaseTaskScope),
    defaults.value(AssistantInputTarget.TaskScope),
  );
  const lifecycle = nativeChoice(
    Object.values(DatabaseTaskLifecycle),
    configured.value(AssistantInputTarget.TaskLifecycle),
  );
  const defaultLifecycle = nativeChoice(
    Object.values(DatabaseTaskLifecycle),
    defaults.value(AssistantInputTarget.TaskLifecycle),
  );
  const dueValue = params.get("due");
  const due = Object.values(DatabaseTaskDuePreset).find(
    (value) => value === dueValue,
  );
  const statusValue = params.get("status");
  const sort =
    Object.values(DatabaseTaskSort).find(
      (value) => value === params.get("sort"),
    ) ?? DatabaseTaskSort.Due;
  const statusGroup = Object.values(DatabaseStatusGroup).find(
    (value) => value === statusValue,
  );
  const openOnlyLifecycle =
    !lifecycle || lifecycle === DatabaseTaskLifecycle.Open;
  const statusGroupAllowed = openOnlyLifecycle
    ? statusGroup !== DatabaseStatusGroup.Complete &&
      statusGroup !== DatabaseStatusGroup.Archived
    : lifecycle === DatabaseTaskLifecycle.All;
  const effectiveStatusGroup = statusGroupAllowed ? statusGroup : undefined;
  const projectIds = useMemo(
    () => params.getAll("projectId").filter(Boolean),
    [params],
  );
  const actorTimeZone = useRegionalPreferences().timezone;
  const input = useMemo(
    () => ({
      scope: activeFilters.has(AssistantTaskFilter.Scope) ? scope : undefined,
      lifecycle: activeFilters.has(AssistantTaskFilter.Lifecycle)
        ? lifecycle
        : undefined,
      projectIds: activeFilters.has(AssistantTaskFilter.Destination)
        ? projectIds
        : [],
      assigneeId: activeFilters.has(AssistantTaskFilter.Assignee)
        ? params.get("assigneeId") || undefined
        : undefined,
      statusGroup: activeFilters.has(AssistantTaskFilter.StatusGroup)
        ? effectiveStatusGroup
        : undefined,
      due: activeFilters.has(AssistantTaskFilter.DuePreset) ? due : undefined,
      search: activeFilters.has(AssistantTaskFilter.Search)
        ? params.get("search") || undefined
        : undefined,
      blockedOnly:
        activeFilters.has(AssistantTaskFilter.BlockedOnly) &&
        params.get("blockedOnly") === "true",
      timeZone: actorTimeZone,
      sort,
    }),
    [
      scope,
      lifecycle,
      projectIds,
      params,
      effectiveStatusGroup,
      due,
      actorTimeZone,
      activeFilters,
      sort,
    ],
  );
  const listRead = useWorkspaceTasks(
    input,
    20,
    params.get("after") || undefined,
    () => {
      if (!params.has("after")) return;
      const next = new URLSearchParams(view.location$.value.search);
      next.delete("after");
      setParams(next);
    },
    !kanban && !reviewsView,
  );
  const boardRead = useWorkspaceTaskBoard(input, kanban && !reviewsView);
  const {
    page,
    error,
    isLoading,
    isRefreshing,
    mutate,
    availability,
    identity,
    workspaceId,
    live,
    retryLive,
    refresh,
  } = kanban ? boardRead : listRead;
  const openFormalReviewRef = useRef<
    | ((target: { databaseId: string; rowId: string; runId: string }) => void)
    | null
  >(null);
  const statusAction = useTaskStatusAction(
    async () => {
      await refresh();
    },
    true,
    {
      onOpenFormalReview: (target) => openFormalReviewRef.current?.(target),
    },
  );
  const statusUndoActionsRef = useRef({
    undoLast: statusAction.undoLast,
    dismissUndo: statusAction.dismissUndo,
  });
  statusUndoActionsRef.current = {
    undoLast: statusAction.undoLast,
    dismissUndo: statusAction.dismissUndo,
  };
  useEffect(() => {
    const undo = statusAction.undo;
    if (!undo) return;
    let active = true;
    const toastId = "tasks-status-undo";
    const appliedLabel = tryTaskOptionDisplayName(
      t,
      "task.status",
      undo.appliedValue,
      undo.appliedValue,
    );
    notify.success(
      {
        title: undo.title || t.Status(),
        message: `${t.Status()}: ${appliedLabel}`,
        actions: [
          {
            key: toastId,
            label: t.Undo(),
            onClick: () => {
              void statusUndoActionsRef.current.undoLast();
            },
          },
        ],
        onDismiss: () => {
          if (active) statusUndoActionsRef.current.dismissUndo();
        },
      },
      { id: toastId, duration: 6000 },
    );
    return () => {
      active = false;
      notify.dismiss(toastId);
    };
  }, [statusAction.undo, t]);
  const dueAction = useTaskDueAction(async () => {
    await refresh();
  }, actorTimeZone);
  const destinationsRead = useTaskDestinations();
  const projects = destinationsRead.readyDestinations;
  const assistanceDestination = taskAssistanceDestination(
    input.projectIds,
    destinationsRead.defaultDestination?.databaseId,
    destinationsRead.readyDestinations,
  );
  const projectsLoading = destinationsRead.isLoading;
  const projectsError = destinationsRead.destinationError;
  const retryProjects = destinationsRead.mutate;
  const [creationOpen, setCreationOpen] = useState(false);
  const [reviewRequestOpen, setReviewRequestOpen] = useState(false);
  const [recurrenceOpen, setRecurrenceOpen] = useState(false);
  const pendingReviewCount = usePendingDocumentReviewCount(
    availability.status === "available",
  );
  const [openedAssistance, setOpenedAssistance] = useState<string | null>(null);
  const assistanceScope = JSON.stringify([
    identity,
    assistanceDestination?.databaseId,
  ]);
  const [assistanceSection, setAssistanceSection] = useState<string | null>(
    "assistance",
  );
  useEffect(() => {
    // A restored tool layout cannot open assistance, including after account ABA.
    setOpenedAssistance(null);
    const actorId = assistanceOwner.account?.id;
    const subscription = assistanceOwner.server?.account$.subscribe(
      (account) => {
        if (account?.id !== actorId) setOpenedAssistance(null);
      },
    );
    return () => subscription?.unsubscribe();
  }, [assistanceOwner.server, assistanceOwner.account?.id, assistanceScope]);
  useEffect(() => {
    // Intent mounts the native surface first; showTool cannot open an
    // unregistered surface during the originating menu event.
    if (
      openedAssistance === assistanceScope &&
      availability.status === "available" &&
      assistanceDestination?.databaseId
    ) {
      view.showTool("database-settings");
    }
  }, [
    openedAssistance,
    assistanceScope,
    availability.status,
    assistanceDestination?.databaseId,
    view,
  ]);
  const [creationOrigin, setCreationOrigin] =
    useState<TaskCreationOrigin>("tasks");
  const [creationReturn, setCreationReturn] = useState({
    path: "/home",
    scroll: null as string | null,
  });
  const [lastCreatedRowId, setLastCreatedRowId] = useState<string | null>(null);
  const creationTrigger = useRef<HTMLButtonElement>(null);
  const reviewRequestTrigger = useRef<HTMLButtonElement>(null);
  const quickAddInputRef = useRef<HTMLInputElement>(null);
  const [kanbanQuickAddRequest, setKanbanQuickAddRequest] = useState(0);
  const assistanceTrigger = useRef<HTMLButtonElement>(null);
  const recurrenceFallbackTrigger = useRef<HTMLButtonElement>(null);
  const recurrenceReturnFocusRef = useRef<HTMLElement | null>(null);
  const detailTrigger = useRef<HTMLElement | null>(null);
  const dueFocusRequest = useRef(0);
  const [dueFocus, setDueFocus] = useState<{
    databaseId: string;
    rowId: string;
    request: number;
  } | null>(null);
  const reviewFocusRequest = useRef(0);
  const [reviewFocus, setReviewFocus] = useState<{
    databaseId: string;
    rowId: string;
    request: number;
  } | null>(null);
  const searchControl = useRef<HTMLInputElement>(null);
  const selectedRowId = params.get("rowId");
  const selectedDatabaseId = params.get("databaseId");
  const detailWasVisible = useRef(false);
  const { navigation: taskNavigation, reset: resetTaskNavigation } =
    useTaskDetailNavigation(
      identity && selectedDatabaseId
        ? `${identity}:${selectedDatabaseId}`
        : null,
      selectedRowId,
      (rowId) => {
        // A detail click can precede the Router render after a filter change.
        // Preserve the owning View's already-committed query at invocation.
        const next = new URLSearchParams(view.location$.value.search);
        next.set("rowId", rowId);
        setParams(next);
      },
    );
  const requestTaskLeave = taskNavigation.requestLeave;
  const lifecycleAction = useTaskRowLifecycleAction(
    async () => {
      await refresh();
    },
    (deletedDatabaseId, deletedRowId) => {
      const next = new URLSearchParams(view.history.location.search);
      if (
        next.get("databaseId") === deletedDatabaseId &&
        next.get("rowId") === deletedRowId
      ) {
        resetTaskNavigation();
        setDueFocus(null);
        setReviewFocus(null);
        const home = taskHomeReturnIntent(next);
        if (home) {
          view.hideTool("task-details");
          view.replace(
            taskCreationReturnRoute(
              home.returnTo,
              home.returnScroll,
              home.returnRowId,
            ),
          );
          return;
        }
        next.delete("rowId");
        next.delete("databaseId");
        setParams(next);
        view.hideTool("task-details");
      }
    },
    true,
    {
      requestLeave: requestTaskLeave,
      isSelectedTask: (target) => {
        const current = new URLSearchParams(view.history.location.search);
        return (
          current.get("databaseId") === target.databaseId &&
          current.get("rowId") === target.rowId
        );
      },
      onDeletedFocusFallback: () => {
        (
          creationTrigger.current ??
          reviewRequestTrigger.current ??
          searchControl.current
        )?.focus();
      },
    },
  );
  const openTask = (
    databaseId: string,
    rowId: string,
    trigger?: HTMLElement | null,
    focusDue = false,
    search?: URLSearchParams,
    focusReview = false,
  ) => {
    requestTaskLeave?.(() => {
      resetTaskNavigation();
      setDueFocus(
        focusDue
          ? { databaseId, rowId, request: ++dueFocusRequest.current }
          : null,
      );
      setReviewFocus(
        focusReview
          ? { databaseId, rowId, request: ++reviewFocusRequest.current }
          : null,
      );
      detailTrigger.current =
        trigger ?? (document.activeElement as HTMLElement | null);
      const next = new URLSearchParams(search ?? view.history.location.search);
      next.set("rowId", rowId);
      next.set("databaseId", databaseId);
      setParams(next);
    });
  };
  openFormalReviewRef.current = ({ databaseId, rowId }) => {
    openTask(databaseId, rowId, undefined, false, undefined, true);
  };
  const closeTask = useCallback(() => {
    requestTaskLeave?.(() => {
      setDueFocus(null);
      setReviewFocus(null);
      const next = new URLSearchParams(view.history.location.search);
      const home = taskHomeReturnIntent(next);
      if (home) {
        view.hideTool("task-details");
        view.replace(
          taskCreationReturnRoute(
            home.returnTo,
            home.returnScroll,
            home.returnRowId,
          ),
        );
        return;
      }
      next.delete("rowId");
      next.delete("databaseId");
      setParams(next);
      view.hideTool("task-details");
      if (
        kanban &&
        page?.rows.some(
          (row) =>
            row.databaseId === selectedDatabaseId &&
            row.rowId === selectedRowId,
        )
      ) {
        setBoardFocus((previous) => ({
          requestId: (previous?.requestId ?? 0) + 1,
          selection: {
            cardId: taskCardId(selectedDatabaseId!, selectedRowId!),
          },
        }));
        return;
      }
      requestAnimationFrame(() => {
        const trigger = detailTrigger.current;
        (trigger?.isConnected
          ? trigger
          : (creationTrigger.current ??
            reviewRequestTrigger.current ??
            searchControl.current)
        )?.focus();
      });
    });
  }, [
    setParams,
    view,
    requestTaskLeave,
    kanban,
    page,
    selectedDatabaseId,
    selectedRowId,
  ]);
  useEffect(() => {
    // `<ViewContextSurface surfaceId="task-details">` only mounts once
    // `identity` is available; wait for it so `view.showTool` is never dropped
    // on cold deep links or post-login/account-switch hydration.
    if (isActiveView && selectedRowId && selectedDatabaseId && identity) {
      view.hideTool("database-settings");
      view.showTool("task-details");
    }
  }, [
    isActiveView,
    selectedRowId,
    selectedDatabaseId,
    identity,
    dueFocus?.request,
    reviewFocus?.request,
    view,
  ]);
  useEffect(() => {
    // The panel is shared; another pane closing it must not clear this Task URL.
    if (!isActiveView) {
      detailWasVisible.current = false;
      return;
    }
    // Closing the global host only collapses this retained editor. Removing
    // the Task tool itself is the explicit close that clears its URL identity.
    const visible = toolLayout.visibleToolIds.includes("task-details");
    // A deliberate assistance switch temporarily hides this body, retaining
    // its URL/native selection for the return journey.
    if (
      detailWasVisible.current &&
      !visible &&
      selectedRowId &&
      openedAssistance !== assistanceScope
    )
      closeTask();
    detailWasVisible.current = visible;
  }, [
    isActiveView,
    toolLayout.visibleToolIds,
    selectedRowId,
    closeTask,
    openedAssistance,
    assistanceScope,
  ]);
  useEffect(() => {
    setCreationOpen(false);
    setReviewRequestOpen(false);
    setRecurrenceOpen(false);
    setLastCreatedRowId(null);
    setDueFocus(null);
    setReviewFocus(null);
  }, [identity]);
  useEffect(() => {
    if (!reviewsView) setReviewRequestOpen(false);
  }, [reviewsView]);
  useEffect(() => {
    if (
      !canCreate ||
      availability.status !== "available" ||
      params.get("create") !== "task"
    )
      return;
    const intent = consumeTaskCreationIntent(params);
    if (!intent) return;
    setCreationOrigin(intent.origin);
    setCreationReturn({ path: intent.returnTo, scroll: intent.returnScroll });
    const query = intent.remaining.toString();
    workbench.open(`/tasks${query ? `?${query}` : ""}`, {
      at: "active",
      replaceHistory: true,
    });
    setCreationOpen(true);
  }, [params, canCreate, availability.status, workbench]);

  const update = (key: string, value?: string | null) => {
    // Consecutive controls can act before the router renders the previous edit.
    const next = new URLSearchParams(view.location$.value.search);
    next.delete("after");
    next.delete(key);
    if (value) next.set(key, value);
    setParams(next);
  };
  const filterLabel = (key: string, value: string) => {
    if (key === "projectId") {
      const project = projects.find((project) => project.id === value);
      return project?.workspaceTasks
        ? t["com.myoxus.common.without-project"]()
        : (project?.title ?? t["com.myoxus.database.tasks.destination"]());
    }
    if (key === "assigneeId")
      return (
        (assignee && !assignee.removed ? assignee.name : undefined) ??
        page?.rows
          .flatMap((row) => row.assignees)
          .find((user) => user.id === value)?.name ??
        t["com.myoxus.database.property.assignees"]()
      );
    if (key === "blockedOnly")
      return t["com.myoxus.database.progress.blocked"]();
    const labels: Record<string, string> = {
      [DatabaseStatusGroup.NotStarted]:
        t["com.myoxus.database.progress.group.not-started"](),
      [DatabaseStatusGroup.Active]:
        t["com.myoxus.database.progress.group.active"](),
      [DatabaseStatusGroup.Complete]:
        t["com.myoxus.database.progress.group.complete"](),
      [DatabaseStatusGroup.Archived]:
        t["com.myoxus.database.progress.group.archived"](),
      [DatabaseTaskDuePreset.Overdue]:
        t["com.myoxus.database.progress.overdue"](),
      [DatabaseTaskDuePreset.Today]: t["com.myoxus.common.calendar.today"](),
      [DatabaseTaskDuePreset.NextSevenDays]:
        t["com.myoxus.database.tasks.next-seven-days"](),
      [DatabaseTaskDuePreset.Unscheduled]:
        t["com.myoxus.database.tasks.unscheduled"](),
    };
    return (
      labels[value] ??
      (key === "due" ? t["com.myoxus.database.property.due"]() : t.Status())
    );
  };
  const status =
    availability.status === "unavailable"
      ? "local-unavailable"
      : error &&
          !(
            kanban &&
            page &&
            !["forbidden", "missing"].includes(classifyDatabaseError(error))
          )
        ? classifyDatabaseError(error)
        : (isLoading && !isRefreshing) || !page
          ? "loading"
          : "ready";
  const emptyLabel =
    status === "local-unavailable"
      ? t["com.myoxus.database.server-backed-only.title"]()
      : status === "forbidden"
        ? t["com.myoxus.database.embed.forbidden"]()
        : status === "offline"
          ? t["com.myoxus.database.embed.offline"]()
          : t["com.myoxus.database.embed.unavailable"]();
  const openProject = (databaseId: string, rowId?: string) =>
    workbench.open(
      `/databases/${databaseId}${rowId ? `?${new URLSearchParams({ rowId })}` : ""}`,
      { at: "active" },
    );
  const scopeChoices = sourceChoices(
    AssistantInputTarget.TaskScope,
    Object.values(DatabaseTaskScope),
    "tasks-scope",
  );
  const scopeSegmentChoices = scopeChoices.map((choice) => ({
    ...choice,
    label:
      choice.value === DatabaseTaskScope.Mine
        ? t["com.myoxus.database.tasks.scope-mine"]()
        : choice.label,
  }));
  const lifecycleChoices = sourceChoices(
    AssistantInputTarget.TaskLifecycle,
    Object.values(DatabaseTaskLifecycle),
    "tasks-lifecycle",
  );
  const additionalFilters = {
    projectId: AssistantTaskFilter.Destination,
    assigneeId: AssistantTaskFilter.Assignee,
    status: AssistantTaskFilter.StatusGroup,
    due: AssistantTaskFilter.DuePreset,
    blockedOnly: AssistantTaskFilter.BlockedOnly,
  };
  const changeLifecycle = (nextLifecycle: DatabaseTaskLifecycle) => {
    const next = new URLSearchParams(view.location$.value.search);
    next.delete("after");
    if (nextLifecycle === defaultLifecycle) next.delete("lifecycle");
    else next.set("lifecycle", nextLifecycle);
    // Clear incompatible workflow phases when switching lifecycles.
    if (
      nextLifecycle !== DatabaseTaskLifecycle.Open &&
      nextLifecycle !== DatabaseTaskLifecycle.All
    ) {
      next.delete("status");
    } else if (nextLifecycle === DatabaseTaskLifecycle.Open) {
      const currentStatus = next.get("status");
      if (
        currentStatus === DatabaseStatusGroup.Complete ||
        currentStatus === DatabaseStatusGroup.Archived
      ) {
        next.delete("status");
      }
    }
    setParams(next);
  };
  const toggleProjectFilter = (projectId: string) => {
    const next = new URLSearchParams(view.location$.value.search);
    const current = next.getAll("projectId");
    next.delete("after");
    next.delete("projectId");
    const updated = current.includes(projectId)
      ? current.filter((item) => item !== projectId)
      : [...current, projectId];
    for (const item of updated) next.append("projectId", item);
    setParams(next);
  };
  const resetFilters = () => {
    const next = new URLSearchParams(view.location$.value.search);
    // Removing explicit choices restores the server-authored inventory defaults.
    for (const key of [
      "scope",
      "lifecycle",
      "search",
      "after",
      ...Object.keys(additionalFilters),
    ])
      next.delete(key);
    setParams(next);
  };
  const nonDefaultLifecycle = Boolean(
    activeFilters.has(AssistantTaskFilter.Lifecycle) &&
    lifecycle &&
    defaultLifecycle &&
    lifecycle !== defaultLifecycle,
  );
  const activePopoverFilterCount =
    (nonDefaultLifecycle ? 1 : 0) +
    (activeFilters.has(AssistantTaskFilter.Destination)
      ? projectIds.length
      : 0) +
    (activeFilters.has(AssistantTaskFilter.Assignee) && input.assigneeId
      ? 1
      : 0) +
    (activeFilters.has(AssistantTaskFilter.StatusGroup) && effectiveStatusGroup
      ? 1
      : 0) +
    (activeFilters.has(AssistantTaskFilter.DuePreset) && due ? 1 : 0) +
    (input.blockedOnly ? 1 : 0);
  const canGroupByDue =
    !kanban &&
    sort === DatabaseTaskSort.Due &&
    (!lifecycle || lifecycle === DatabaseTaskLifecycle.Open);
  const hasActiveFilterParam = Boolean(
    params.get("search") ||
    (scope && defaultScope && scope !== defaultScope) ||
    activePopoverFilterCount > 0,
  );
  const toggleDisplay = (
    field: "project" | "description" | "assignees" | "priority",
    enabled: boolean,
  ) => {
    const next = new URLSearchParams(view.location$.value.search);
    const optOut = field === "project" || field === "description";
    const token = optOut ? `no-${field}` : field;
    const values = next.getAll("display").filter((item) => item !== token);
    next.delete("display");
    const shouldIncludeToken = optOut ? !enabled : enabled;
    for (const item of shouldIncludeToken ? [...values, token] : values)
      next.append("display", item);
    setParams(next);
  };
  const toggleGroupByDue = (enabled: boolean) => {
    const next = new URLSearchParams(view.location$.value.search);
    if (enabled) next.delete("group");
    else next.set("group", "none");
    setParams(next);
  };
  const canCreateTask = Boolean(
    assistanceOwner.server &&
    assistanceOwner.account &&
    canCreate &&
    allowsCreate,
  );
  const handleQuickCreated = (task: CreatedTask) => {
    // Keep focus on consecutive capture instead of force-opening Detail;
    // the toast action opens the confirmed task directly even if filtered out.
    void Promise.allSettled([mutate()]);
    notify.success({
      title: t["com.myoxus.database.tasks.created"]({ title: task.title }),
      actions: [
        {
          label: t["com.myoxus.database.row.open-details"](),
          onClick: () =>
            openTask(task.databaseId, task.rowId, undefined, false),
        },
      ],
    });
  };
  useHotkeys(
    [
      [
        "N",
        (event) => {
          if (
            event.repeat ||
            !isActiveView ||
            !canCreateTask ||
            availability.status !== "available" ||
            reviewsView ||
            creationOpen ||
            reviewRequestOpen ||
            recurrenceOpen
          ) {
            return;
          }
          const active = document.activeElement as HTMLElement | null;
          if (
            active &&
            (active.isContentEditable ||
              active.closest(
                '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [data-myoxus-ui-role="popover-content"], [data-myoxus-kanban-composer="true"]',
              ))
          ) {
            return;
          }
          if (
            document.querySelector(
              '[role="dialog"], [role="alertdialog"], [role="menu"], [data-myoxus-ui-role="popover-content"]',
            )
          ) {
            return;
          }
          if (kanban) {
            event.preventDefault();
            setKanbanQuickAddRequest((count) => count + 1);
            return;
          }
          const input = quickAddInputRef.current;
          if (!input || input.disabled) return;
          event.preventDefault();
          input.focus();
        },
        { preventDefault: false },
      ],
    ],
    ["INPUT", "TEXTAREA", "SELECT"],
  );
  const renderInventory = (columns: readonly AssistantTaskSummaryValue[]) =>
    presentation.isLoading ? (
      <Loading />
    ) : !descriptor ? (
      <Notice tone="warning">
        <Button onClick={() => void presentation.mutate()}>{t.Retry()}</Button>
      </Notice>
    ) : status === "loading" ? (
      <Loading />
    ) : status !== "ready" ? (
      <EmptyState
        title={emptyLabel}
        cta={
          status === "offline" || status === "unavailable" ? (
            <Button onClick={() => void mutate()}>{t.Retry()}</Button>
          ) : undefined
        }
      />
    ) : !page ? (
      <Loading />
    ) : (
      <>
        <MyoxusText tone="secondary">
          {kanban && page.rows.length < page.totalCount
            ? t["com.myoxus.database.tasks.loaded"]({
                loaded: page.rows.length.toLocaleString(t.language),
                total: page.totalCount.toLocaleString(t.language),
              })
            : page.totalCount === 1
              ? t["com.myoxus.database.tasks.count_one"]({
                  count: page.totalCount,
                })
              : t["com.myoxus.database.tasks.count_other"]({
                  count: page.totalCount,
                })}
        </MyoxusText>
        {kanban ? (
          <Stack aria-busy={isRefreshing || undefined}>
            {!page.rows.length ? (
              <EmptyState
                media={
                  <ThemedImg
                    fluid
                    alt=""
                    lightSrc={getArtworkUrl("assistant-first-task")}
                  />
                }
                title={
                  !hasActiveFilterParam &&
                  !params.has("after") &&
                  scope === DatabaseTaskScope.Mine &&
                  lifecycle === DatabaseTaskLifecycle.Open
                    ? t["com.myoxus.database.tasks.none-assigned-open"]()
                    : t["com.myoxus.database.tasks.no-matches"]()
                }
                cta={
                  hasActiveFilterParam || params.has("after") ? (
                    <Button variant="secondary" onClick={resetFilters}>
                      {t["com.myoxus.database.view.clear-filters"]()}
                    </Button>
                  ) : !canCreateTask ? undefined : (
                    <Button
                      prefix={<PlusIcon />}
                      variant="secondary"
                      onClick={() => {
                        setCreationOrigin("tasks");
                        setCreationOpen(true);
                      }}
                    >
                      {t["com.myoxus.database.tasks.new-with-details"]()}
                    </Button>
                  )
                }
              />
            ) : null}
            <TaskKanban
              key={boardRead.displayQueryIdentity}
              page={page}
              timeZone={actorTimeZone}
              lifecycle={input.lifecycle ?? DatabaseTaskLifecycle.Open}
              defaultDatabaseId={
                destinationsRead.defaultDestination?.databaseId
              }
              display={display}
              statusAction={statusAction}
              quickAdd={
                canCreateTask &&
                availability.status === "available" &&
                assistanceOwner.server &&
                assistanceOwner.account &&
                identity
                  ? {
                      server: assistanceOwner.server,
                      identity,
                      workspaceId,
                      actorId: assistanceOwner.account.id,
                      scope: input.scope,
                      projects,
                      defaultDestination: projects.find(
                        (project) => project.workspaceTasks,
                      ),
                      initialProjectId:
                        input.projectIds.length === 1
                          ? input.projectIds[0]
                          : undefined,
                      requestCount: kanbanQuickAddRequest,
                      onCreated: handleQuickCreated,
                      onOpenCreatedTask: (task) =>
                        openTask(task.databaseId, task.rowId, undefined, false),
                      onOpenProject: (databaseId) =>
                        workbench.open(`/databases/${databaseId}`, {
                          at: "new-tab",
                        }),
                    }
                  : undefined
              }
              selected={
                selectedDatabaseId && selectedRowId
                  ? taskCardId(selectedDatabaseId, selectedRowId)
                  : undefined
              }
              focusRequest={boardFocus}
              onSelectionTargetChange={(target) => {
                detailTrigger.current = target;
              }}
              onOpenTask={(row, trigger) =>
                openTask(row.databaseId, row.rowId, trigger)
              }
              onOpenDueEditor={(row, trigger) =>
                openTask(row.databaseId, row.rowId, trigger, true)
              }
              onOpenProject={(databaseId, rowId) =>
                openProject(databaseId, rowId)
              }
              dueAction={dueAction}
              lifecycleAction={lifecycleAction}
              showRowActions={columns.includes(
                AssistantTaskSummaryValue.RowActions,
              )}
            />
            {boardRead.error ? (
              <Notice
                tone="warning"
                title={t["com.myoxus.database.embed.unavailable"]()}
              >
                <Button
                  disabled={boardRead.isValidating}
                  onClick={() => void boardRead.retry()}
                >
                  {t.Retry()}
                </Button>
              </Notice>
            ) : page.nextCursor ? (
              <ListPaginationBar
                mode="loadMore"
                hasMore={Boolean(page.nextCursor)}
                loading={boardRead.isLoadingMore}
                loadMoreLabel={
                  boardRead.isLoadingMore
                    ? t.Loading()
                    : t["com.myoxus.database.load-more"]()
                }
                onLoadMore={() => void boardRead.loadMore()}
              />
            ) : null}
          </Stack>
        ) : (
          <Stack gap="sm" aria-busy={isRefreshing || undefined}>
            {canCreateTask && availability.status === "available" ? (
              <TaskQuickAddBar
                inputRef={quickAddInputRef}
                scope={input.scope}
                projects={projects}
                defaultDestination={projects.find(
                  (project) => project.workspaceTasks,
                )}
                destinationsLoading={destinationsRead.isLoading}
                initialProjectId={
                  input.projectIds.length === 1
                    ? input.projectIds[0]
                    : undefined
                }
                onCreated={handleQuickCreated}
                onOpenTask={(task) =>
                  openTask(task.databaseId, task.rowId, undefined, false)
                }
                onOpenProject={(databaseId) =>
                  workbench.open(`/databases/${databaseId}`, { at: "new-tab" })
                }
                onRetryDestinations={() => void retryProjects()}
              />
            ) : null}
            {!page.rows.length ? (
              <EmptyState
                media={
                  <ThemedImg
                    fluid
                    alt=""
                    lightSrc={getArtworkUrl("assistant-first-task")}
                  />
                }
                title={
                  !hasActiveFilterParam &&
                  !params.has("after") &&
                  scope === DatabaseTaskScope.Mine &&
                  lifecycle === DatabaseTaskLifecycle.Open
                    ? t["com.myoxus.database.tasks.none-assigned-open"]()
                    : t["com.myoxus.database.tasks.no-matches"]()
                }
                cta={
                  hasActiveFilterParam || params.has("after") ? (
                    <Button variant="secondary" onClick={resetFilters}>
                      {t["com.myoxus.database.view.clear-filters"]()}
                    </Button>
                  ) : undefined
                }
              />
            ) : (
              (() => {
                const renderNow = new Date();
                const renderTaskRow = (
                  row: (typeof page.rows)[number],
                  precomputedDue?: ReturnType<typeof presentTaskDue>,
                ) => {
                  const due =
                    precomputedDue !== undefined
                      ? precomputedDue
                      : presentTaskDue(
                          row.due,
                          t.language,
                          actorTimeZone,
                          renderNow,
                        );
                  const selected =
                    row.rowId === selectedRowId &&
                    row.databaseId === selectedDatabaseId;
                  const optimisticMatch =
                    statusAction.pending &&
                    statusAction.optimisticTarget?.databaseId ===
                      row.databaseId &&
                    statusAction.optimisticTarget?.rowId === row.rowId
                      ? statusAction.optimisticTarget
                      : null;
                  const complete = optimisticMatch
                    ? typeof optimisticMatch.selection === "boolean"
                      ? optimisticMatch.selection
                      : page.statusOptions.find(
                          (option) => option.id === optimisticMatch.selection,
                        )?.group === DatabaseStatusGroup.Complete
                    : row.status?.group === DatabaseStatusGroup.Complete;
                  const priorityColorRole = row.priority
                    ? resolveTaskPriorityColorRole(
                        row.priority.colorRole,
                        row.priority.id,
                      )
                    : undefined;
                  const dueTone =
                    complete || !due
                      ? ("neutral" as const)
                      : due.bucket === "overdue"
                        ? ("error" as const)
                        : due.bucket === "today"
                          ? ("info" as const)
                          : ("neutral" as const);
                  const visibleAssignees = row.assignees.slice(0, 3);
                  const hiddenAssignees = row.assignees.slice(3);
                  const overflowNames = hiddenAssignees
                    .map((person) => person.name)
                    .filter(Boolean)
                    .join(", ");
                  return (
                    <SurfaceListItem
                      key={`${row.databaseId}:${row.rowId}`}
                      appearance="row"
                      layout="row"
                      alignItems="flex-start"
                      justifyContent="space-between"
                      selected={selected}
                      data-testid={`task-row-${row.rowId}`}
                    >
                      <Group
                        wrap="nowrap"
                        align="flex-start"
                        gap="sm"
                        flex={1}
                        miw={0}
                      >
                        <Checkbox
                          checked={complete}
                          aria-label={`${complete ? t["com.myoxus.database.tasks.reopen"]() : t.Complete()}: ${row.title}`}
                          disabled={
                            !row.canEdit ||
                            Boolean(row.deletedAt) ||
                            !statusAction.canEdit ||
                            Boolean(
                              statusAction.pending || statusAction.uncertain,
                            )
                          }
                          onChange={() =>
                            void statusAction.change(row, !complete)
                          }
                        />
                        <Stack gap="2xs" flex={1} miw={0}>
                          <Group gap="xs" wrap="nowrap" align="center" miw={0}>
                            <Box miw={0} flex="0 1 auto">
                              <WorkbenchLink
                                ref={(node) => {
                                  if (
                                    node &&
                                    row.rowId === selectedRowId &&
                                    !detailTrigger.current?.isConnected
                                  )
                                    detailTrigger.current = node;
                                }}
                                replaceHistory
                                to={`/tasks?${new URLSearchParams(
                                  [...params.entries()]
                                    .filter(
                                      ([key]) =>
                                        key !== "rowId" && key !== "databaseId",
                                    )
                                    .concat([
                                      ["rowId", row.rowId],
                                      ["databaseId", row.databaseId],
                                    ]),
                                )}${workbench.location$.value.hash}`}
                                onClick={(event) => {
                                  if (
                                    event.defaultPrevented ||
                                    inferOpenMode(event) !== "active"
                                  )
                                    return;
                                  // Reset return frames only after the current editor
                                  // accepts leaving; Stay must retain its draft slot.
                                  event.preventDefault();
                                  openTask(
                                    row.databaseId,
                                    row.rowId,
                                    event.currentTarget as HTMLElement,
                                  );
                                }}
                              >
                                <MyoxusText
                                  component="span"
                                  tone={complete ? "secondary" : undefined}
                                  lineClamp={2}
                                  preserveWhitespace
                                  title={row.title}
                                >
                                  {row.title}
                                </MyoxusText>
                              </WorkbenchLink>
                            </Box>
                            {row.isSubtask ? (
                              <Badge
                                fixed
                                title={t["com.myoxus.database.tasks.subtask"]()}
                              >
                                {t["com.myoxus.database.tasks.subtask-short"]()}
                              </Badge>
                            ) : null}
                          </Group>
                          {display.description && row.descriptionPreview ? (
                            <MyoxusText
                              tone="secondary"
                              typographySlot="body-small"
                              lineClamp={1}
                            >
                              {row.descriptionPreview}
                            </MyoxusText>
                          ) : null}
                          <Group gap="xs" wrap="wrap" align="center">
                            <TaskStatusPill
                              row={row}
                              statusOptions={page.statusOptions}
                              statusAction={statusAction}
                            />
                            {row.documentReviewRole ===
                            DocumentReviewTaskRole.REVIEW ? (
                              <Badge
                                fixed
                                tone={
                                  row.activeDocumentReviewRunId
                                    ? "info"
                                    : "neutral"
                                }
                                prefix={<FileClockIcon aria-hidden="true" />}
                                data-testid={`task-row-review-badge-${row.rowId}`}
                              >
                                {t["com.myoxus.database.review.hub.badge"]()}
                              </Badge>
                            ) : null}
                            {display.project &&
                            columns.includes(
                              AssistantTaskSummaryValue.Destination,
                            ) &&
                            destinationsRead.defaultDestination &&
                            row.databaseId !==
                              destinationsRead.defaultDestination.databaseId ? (
                              <Badge truncate title={row.projectTitle}>
                                {row.projectTitle}
                              </Badge>
                            ) : null}
                            <TaskBlockerIndicator counts={row.blockers} />
                            {display.priority && row.priority ? (
                              <Badge
                                fixed
                                tagColorRole={priorityColorRole}
                                data-testid={`task-row-priority-${row.rowId}`}
                              >
                                {taskOptionDisplayName(
                                  t,
                                  "task.priority",
                                  row.priority.id,
                                )}
                              </Badge>
                            ) : null}
                            {display.assignees && row.assignees.length > 0 ? (
                              <Group
                                gap="2xs"
                                wrap="nowrap"
                                align="center"
                                data-testid={`task-row-assignees-${row.rowId}`}
                              >
                                <AvatarStack>
                                  {visibleAssignees.map((person) => (
                                    <TaskAssigneeAvatar
                                      key={person.id}
                                      userId={person.id}
                                      name={person.name ?? ""}
                                    />
                                  ))}
                                </AvatarStack>
                                {hiddenAssignees.length > 0 ? (
                                  <Tooltip content={overflowNames}>
                                    <Badge
                                      fixed
                                      tone="neutral"
                                      aria-label={overflowNames || undefined}
                                    >
                                      +
                                      {hiddenAssignees.length.toLocaleString(
                                        t.language,
                                      )}
                                    </Badge>
                                  </Tooltip>
                                ) : null}
                              </Group>
                            ) : null}
                          </Group>
                        </Stack>
                      </Group>
                      <Group gap="xs" wrap="nowrap" align="center">
                        {columns.includes(AssistantTaskSummaryValue.Due) &&
                        due ? (
                          <Badge
                            component="button"
                            type="button"
                            fixed
                            tone={dueTone}
                            onClick={(event) => {
                              event.stopPropagation();
                              openTask(
                                row.databaseId,
                                row.rowId,
                                event.currentTarget,
                                true,
                              );
                            }}
                            aria-label={`${t["com.myoxus.database.property.due"]()}: ${due.label}`}
                            data-testid={`task-row-due-${row.rowId}`}
                          >
                            {due.label}
                          </Badge>
                        ) : null}
                        {columns.includes(
                          AssistantTaskSummaryValue.RowActions,
                        ) ? (
                          <TaskRowActionMenu
                            row={row}
                            statusOptions={page.statusOptions}
                            defaultDatabaseId={
                              destinationsRead.defaultDestination?.databaseId
                            }
                            statusAction={statusAction}
                            dueAction={dueAction}
                            lifecycleAction={lifecycleAction}
                            onOpenDetails={(trigger) =>
                              openTask(row.databaseId, row.rowId, trigger)
                            }
                            onOpenDueEditor={(trigger) =>
                              openTask(row.databaseId, row.rowId, trigger, true)
                            }
                            onOpenProject={(databaseId) =>
                              openProject(databaseId, row.rowId)
                            }
                          />
                        ) : null}
                      </Group>
                    </SurfaceListItem>
                  );
                };

                const grouped = canGroupByDue && display.groupByDue;
                const dueBuckets = grouped
                  ? (() => {
                      const buckets: Record<
                        "overdue" | "today" | "upcoming" | "unscheduled",
                        {
                          row: (typeof page.rows)[number];
                          due: ReturnType<typeof presentTaskDue>;
                        }[]
                      > = {
                        overdue: [],
                        today: [],
                        upcoming: [],
                        unscheduled: [],
                      };
                      for (const row of page.rows) {
                        const due = presentTaskDue(
                          row.due,
                          t.language,
                          actorTimeZone,
                          renderNow,
                        );
                        if (!due) buckets.unscheduled.push({ row, due });
                        else buckets[due.bucket].push({ row, due });
                      }
                      return (
                        [
                          {
                            key: "overdue" as const,
                            label: t["com.myoxus.database.progress.overdue"](),
                            tone: "danger" as const,
                            badgeTone: "error" as const,
                            items: buckets.overdue,
                          },
                          {
                            key: "today" as const,
                            label: t["com.myoxus.common.calendar.today"](),
                            tone: "primary" as const,
                            badgeTone: "info" as const,
                            items: buckets.today,
                          },
                          {
                            key: "upcoming" as const,
                            label: t["com.myoxus.database.tasks.upcoming"](),
                            tone: "secondary" as const,
                            badgeTone: "neutral" as const,
                            items: buckets.upcoming,
                          },
                          {
                            key: "unscheduled" as const,
                            label: t["com.myoxus.database.tasks.unscheduled"](),
                            tone: "secondary" as const,
                            badgeTone: "neutral" as const,
                            items: buckets.unscheduled,
                          },
                        ] as const
                      ).filter((bucket) => bucket.items.length > 0);
                    })()
                  : null;

                return (
                  <Stack gap="md">
                    {dueBuckets ? (
                      dueBuckets.map((bucket) => (
                        <Stack
                          key={bucket.key}
                          gap="xs"
                          data-testid={`tasks-group-${bucket.key}`}
                        >
                          <SurfaceListHeader density="section">
                            <SurfaceListHeaderTitle tone={bucket.tone}>
                              {bucket.label}
                              <Badge tone={bucket.badgeTone} fixed>
                                {bucket.items.length.toLocaleString(t.language)}
                              </Badge>
                            </SurfaceListHeaderTitle>
                          </SurfaceListHeader>
                          <SurfaceList
                            label={bucket.label}
                            data-testid={`tasks-list-${bucket.key}`}
                          >
                            {bucket.items.map(({ row, due }) =>
                              renderTaskRow(row, due),
                            )}
                          </SurfaceList>
                        </Stack>
                      ))
                    ) : (
                      <SurfaceList
                        label={t["com.myoxus.database.progress.tasks"]()}
                        data-testid="tasks-list"
                      >
                        {page.rows.map((row) => renderTaskRow(row))}
                      </SurfaceList>
                    )}
                    {params.has("after") || page.nextCursor ? (
                      <ListPaginationBar
                        mode="step"
                        canGoPrevious={params.has("after")}
                        previousLabel={t["common.first-page"]()}
                        onPrevious={() => update("after")}
                        canGoNext={Boolean(page.nextCursor)}
                        nextLabel={t["common.next"]()}
                        onNext={() => {
                          if (!page.nextCursor) return;
                          const next = new URLSearchParams(params);
                          next.set("after", page.nextCursor);
                          setParams(next);
                        }}
                      />
                    ) : null}
                  </Stack>
                );
              })()
            )}
          </Stack>
        )}
      </>
    );
  return (
    <ContextDocumentAssistance
      databaseId={assistanceDestination?.databaseId}
      title={assistanceDestination?.title ?? ""}
      projectId={
        assistanceDestination && !assistanceDestination.workspaceTasks
          ? assistanceDestination.databaseId
          : undefined
      }
      enabled={
        availability.status === "available" && Boolean(assistanceDestination)
      }
      requestOpen={(open) => {
        if (taskNavigation.requestLeave) taskNavigation.requestLeave(open);
        else open();
      }}
      onShow={() => {
        setOpenedAssistance(assistanceScope);
        setAssistanceSection("assistance");
        view.hideTool("task-details");
        view.showTool("database-settings");
      }}
      onClose={() => {
        setOpenedAssistance(null);
        view.hideTool("database-settings");
        if (selectedRowId && selectedDatabaseId) view.showTool("task-details");
        requestAnimationFrame(() => {
          const trigger = detailTrigger.current;
          (trigger?.isConnected ? trigger : assistanceTrigger.current)?.focus();
        });
      }}
    >
      {({ content, available }) => (
        <>
          {openedAssistance === assistanceScope &&
          availability.status === "available" &&
          assistanceDestination ? (
            <DatabaseWorkbenchContextSurface
              label={t["com.myoxus.assistance.title"]()}
            >
              <WorkbenchContextScrollRoot>
                <Scrollable.Viewport scrollbars="y">
                  <Accordion
                    value={assistanceSection}
                    onChange={(value) => {
                      if (!Array.isArray(value)) setAssistanceSection(value);
                    }}
                  >
                    {content ? (
                      <AccordionItem value="assistance">
                        <AccordionControl>
                          {t["com.myoxus.assistance.title"]()}
                        </AccordionControl>
                        <AccordionPanel>{content}</AccordionPanel>
                      </AccordionItem>
                    ) : null}
                    {availability.status === "available" &&
                    assistanceDestination ? (
                      <AccordionItem value="automations">
                        <AccordionControl>
                          {t["com.myoxus.database.automation.title"]()}
                        </AccordionControl>
                        <AccordionPanel>
                          <DatabaseAutomationsPanel
                            key={JSON.stringify([
                              identity,
                              assistanceDestination.databaseId,
                            ])}
                            workspaceId={workspaceId}
                            databaseId={assistanceDestination.databaseId}
                            canUseTaskAssistance={available}
                            canEdit={false}
                          />
                        </AccordionPanel>
                      </AccordionItem>
                    ) : null}
                  </Accordion>
                </Scrollable.Viewport>
              </WorkbenchContextScrollRoot>
            </DatabaseWorkbenchContextSurface>
          ) : null}
          <WorkbenchToolLayoutBinding
            workspaceId={workspaceId}
            viewFamily="database"
          />
          {selectedRowId && selectedDatabaseId && identity ? (
            <ViewContextSurface
              surfaceId="task-details"
              label={t["com.myoxus.database.row_detail.task-title"]()}
              icon={<ListChecksIcon />}
              viewFamilies={TASK_VIEW_FAMILIES}
              beforeClose={taskNavigation.requestLeave}
              retainBodyWhenCollapsed
            >
              <TaskDetailNavigationContext.Provider value={taskNavigation}>
                <TaskDetail
                  key={`${identity}:${selectedDatabaseId}:${selectedRowId}`}
                  databaseId={selectedDatabaseId}
                  rowId={selectedRowId}
                  focusDue={
                    dueFocus?.databaseId === selectedDatabaseId &&
                    dueFocus.rowId === selectedRowId
                      ? dueFocus.request
                      : undefined
                  }
                  onDueFocused={(request) =>
                    setDueFocus((current) =>
                      current?.request === request ? null : current,
                    )
                  }
                  focusReview={
                    reviewFocus?.databaseId === selectedDatabaseId &&
                    reviewFocus.rowId === selectedRowId
                      ? reviewFocus.request
                      : undefined
                  }
                  onReviewFocused={(request) =>
                    setReviewFocus((current) =>
                      current?.request === request ? null : current,
                    )
                  }
                  onChanged={async () => {
                    await refresh();
                  }}
                  onOpenDoc={(docId) =>
                    workbench.open(`/${docId}`, { at: "active" })
                  }
                  onOpenProject={(databaseId) =>
                    openProject(databaseId, selectedRowId)
                  }
                  onOpenTask={(databaseId, rowId) =>
                    openTask(databaseId, rowId)
                  }
                />
              </TaskDetailNavigationContext.Provider>
            </ViewContextSurface>
          ) : null}
          <ViewTitle title={t["com.myoxus.database.progress.tasks"]()} />
          <ViewIcon icon="collection" />
          <ViewHeader>
            <WorkbenchHeaderFrame
              left={
                <Group gap="xs" wrap="nowrap" align="center">
                  <ViewSwitcher
                    aria-label={t.switchView()}
                    value={viewMode}
                    items={[
                      {
                        value: "list",
                        label: t["com.myoxus.database.view.list"](),
                        icon: <AllDocsListViewIcon />,
                        testId: "tasks-view-list",
                      },
                      {
                        value: "kanban",
                        label: t["com.myoxus.database.view.kanban"](),
                        icon: <DatabaseKanbanViewIcon />,
                        testId: "tasks-view-kanban",
                      },
                      {
                        value: "reviews",
                        label:
                          pendingReviewCount > 0
                            ? `${t["com.myoxus.database.review.hub.title"]()} (${pendingReviewCount})`
                            : t["com.myoxus.database.review.hub.title"](),
                        icon: <FileClockIcon />,
                        testId: "tasks-view-reviews",
                      },
                    ]}
                    onChange={(value) => {
                      const next = new URLSearchParams(
                        view.location$.value.search,
                      );
                      next.delete("after");
                      if (value === "kanban" || value === "reviews") {
                        next.set("view", value);
                      } else {
                        next.delete("view");
                      }
                      setParams(next);
                    }}
                  />
                  {pendingReviewCount > 0
                    ? (() => {
                        const pendingLabel =
                          pendingReviewCount === 1
                            ? t[
                                "com.myoxus.database.review.hub.pending-badge_one"
                              ]({
                                count: pendingReviewCount,
                              })
                            : t[
                                "com.myoxus.database.review.hub.pending-badge_other"
                              ]({
                                count: pendingReviewCount,
                              });
                        return (
                          <Tooltip content={pendingLabel}>
                            <Badge
                              component="button"
                              type="button"
                              fixed
                              tone="info"
                              aria-label={pendingLabel}
                              data-testid="tasks-reviews-pending-badge"
                              onClick={() => {
                                const next = new URLSearchParams(
                                  view.location$.value.search,
                                );
                                next.delete("after");
                                next.set("view", "reviews");
                                setParams(next);
                              }}
                            >
                              {pendingReviewCount}
                            </Badge>
                          </Tooltip>
                        );
                      })()
                    : null}
                </Group>
              }
              title={
                <WorkbenchHeaderTitle>
                  {reviewsView
                    ? t["com.myoxus.database.review.hub.title"]()
                    : t["com.myoxus.database.progress.tasks"]()}
                </WorkbenchHeaderTitle>
              }
              right={
                availability.status === "available" &&
                assistanceOwner.server &&
                assistanceOwner.account ? (
                  <Group gap="xs" wrap="nowrap">
                    {reviewsView ? (
                      canCreate ? (
                        <Button
                          ref={reviewRequestTrigger}
                          prefix={<FileClockIcon />}
                          variant="primary"
                          onClick={() => setReviewRequestOpen(true)}
                          data-testid="tasks-request-review"
                        >
                          {t["com.myoxus.database.review.request.submit"]()}
                        </Button>
                      ) : null
                    ) : canCreate && allowsCreate ? (
                      <Button
                        ref={creationTrigger}
                        prefix={<PlusIcon />}
                        variant="primary"
                        onClick={() => {
                          setCreationOrigin("tasks");
                          setCreationOpen(true);
                        }}
                        data-testid="tasks-new-task"
                      >
                        {t["com.myoxus.database.tasks.new-with-details"]()}
                      </Button>
                    ) : null}
                    <HeaderMenuButton
                      ref={assistanceTrigger}
                      ariaLabel={t["com.myoxus.common.open-menu"]()}
                      data-testid="tasks-assistance-menu"
                      items={
                        <MenuPanel panelWidth="display">
                          {!reviewsView ? (
                            <>
                              <MenuSectionLabel>
                                {t["com.myoxus.explorer.display-menu.button"]()}
                              </MenuSectionLabel>
                              {!kanban ? (
                                <MenuItem
                                  prefixIcon={<LayersIcon />}
                                  checked={canGroupByDue && display.groupByDue}
                                  disabled={!canGroupByDue}
                                  closeMenuOnClick={false}
                                  onSelect={() =>
                                    toggleGroupByDue(!display.groupByDue)
                                  }
                                  data-testid="tasks-display-group-by-due"
                                >
                                  {t[
                                    "com.myoxus.database.tasks.group-by-due"
                                  ]()}
                                </MenuItem>
                              ) : null}
                              <MenuOptionGroup>
                                {(
                                  [
                                    [
                                      "project",
                                      t[
                                        "com.myoxus.database.template.profile.project"
                                      ](),
                                    ],
                                    [
                                      "assignees",
                                      t[
                                        "com.myoxus.database.property.assignees"
                                      ](),
                                    ],
                                    [
                                      "priority",
                                      t[
                                        "com.myoxus.database.property.priority"
                                      ](),
                                    ],
                                    [
                                      "description",
                                      t[
                                        "com.myoxus.database.tasks.description-preview"
                                      ](),
                                    ],
                                  ] as const
                                ).map(([field, label]) => (
                                  <MenuOptionButton
                                    key={field}
                                    active={display[field]}
                                    onClick={() =>
                                      toggleDisplay(field, !display[field])
                                    }
                                    data-testid={`tasks-display-${field}`}
                                  >
                                    {label}
                                  </MenuOptionButton>
                                ))}
                              </MenuOptionGroup>
                              <MenuSeparator />
                            </>
                          ) : null}
                          <MenuSectionLabel>
                            {t["com.myoxus.common.management"]()}
                          </MenuSectionLabel>
                          <MenuItem
                            prefixIcon={<RefreshCwIcon />}
                            disabled={
                              !assistanceOwner.server ||
                              !assistanceOwner.identity
                            }
                            onSelect={() => {
                              recurrenceReturnFocusRef.current =
                                assistanceTrigger.current;
                              setRecurrenceOpen(true);
                            }}
                            data-testid="tasks-manage-recurrences"
                          >
                            {t["com.myoxus.recurrence.manage"]()}
                          </MenuItem>
                          {assistanceDestination ? (
                            <MenuItem
                              prefixIcon={<ZapIcon />}
                              onSelect={() => {
                                const open = () => {
                                  setOpenedAssistance(assistanceScope);
                                  setAssistanceSection("automations");
                                  view.hideTool("task-details");
                                  view.showTool("database-settings");
                                };
                                if (taskNavigation.requestLeave)
                                  taskNavigation.requestLeave(open);
                                else open();
                              }}
                              data-testid="tasks-manage-automations"
                            >
                              {t["com.myoxus.database.automation.title"]()}
                            </MenuItem>
                          ) : null}
                          <MenuSeparator />
                          <MenuSectionLabel>
                            {t["com.myoxus.assistance.title"]()}
                          </MenuSectionLabel>
                          <ContextDocumentAssistanceSubmenu
                            target={
                              assistanceDestination
                                ? {
                                    databaseId:
                                      assistanceDestination.databaseId,
                                    title: assistanceDestination.title,
                                    projectId:
                                      assistanceDestination.workspaceTasks
                                        ? undefined
                                        : assistanceDestination.databaseId,
                                    returnFocusRef: assistanceTrigger,
                                  }
                                : undefined
                            }
                            label={t[
                              "com.myoxus.assistance.document-assistants"
                            ]()}
                            testId="tasks-document-assistants-menu"
                          />
                          <AssistancePreference
                            service={assistanceOwner.server.scope.get(
                              UserPreferencesService,
                            )}
                            workspaceId={workspaceId}
                            projectId={
                              assistanceDestination &&
                              !assistanceDestination.workspaceTasks
                                ? assistanceDestination.databaseId
                                : undefined
                            }
                            menu
                          />
                          {status === "ready" &&
                          page &&
                          !page.coverageComplete ? (
                            <>
                              <MenuSeparator />
                              <TaskCoverageNotice
                                menu
                                coverageComplete={page.coverageComplete}
                                unavailableProjects={page.unavailableProjects}
                                onRetry={() => void mutate()}
                              />
                            </>
                          ) : null}
                        </MenuPanel>
                      }
                    />
                  </Group>
                ) : undefined
              }
            />
          </ViewHeader>
          <ViewBody>
            <Scrollable.Viewport
              ref={inventoryScroll}
              onScroll={(event) => {
                scrollPositions.current[viewMode] =
                  event.currentTarget.scrollTop;
              }}
              scrollbars="y"
              fill
            >
              <PageContentRail
                spacious
                scroll
                width="wide"
                data-testid="workspace-tasks"
              >
                {reviewsView ? (
                  <DocumentReviewHub
                    onOpenTask={(databaseId, rowId) =>
                      openTask(databaseId, rowId)
                    }
                    onRequestNewReview={
                      canCreate ? () => setReviewRequestOpen(true) : undefined
                    }
                  />
                ) : (
                  <Stack>
                    {!live && availability.status === "available" ? (
                      <Notice
                        tone="warning"
                        title={t["com.myoxus.database.realtime.unavailable"]()}
                      >
                        <Button
                          variant="plain"
                          onClick={() => {
                            retryLive();
                            void mutate();
                          }}
                        >
                          {t.Retry()}
                        </Button>
                      </Notice>
                    ) : null}
                    {statusAction.failed || statusAction.uncertain ? (
                      <Notice
                        tone="warning"
                        title={
                          statusAction.uncertain
                            ? statusAction.refreshFailed
                              ? t[
                                  "com.myoxus.database.tasks.status-refresh-failed"
                                ]()
                              : t[
                                  "com.myoxus.database.tasks.status-unconfirmed"
                                ]()
                            : t["com.myoxus.common.operation-failed"]()
                        }
                      >
                        {statusAction.uncertain ? (
                          <Button
                            disabled={Boolean(statusAction.pending)}
                            onClick={() => void statusAction.recover()}
                          >
                            {t["com.myoxus.database.conflict.reload"]()}
                          </Button>
                        ) : null}
                      </Notice>
                    ) : null}
                    {dueAction.failed || dueAction.uncertain ? (
                      <Notice
                        tone="warning"
                        title={
                          dueAction.uncertain
                            ? dueAction.refreshFailed
                              ? t[
                                  "com.myoxus.database.tasks.due-refresh-failed"
                                ]()
                              : t["com.myoxus.database.tasks.due-unconfirmed"]()
                            : t["com.myoxus.common.operation-failed"]()
                        }
                      >
                        {dueAction.uncertain ? (
                          <Button
                            disabled={Boolean(dueAction.pending)}
                            onClick={() => void dueAction.recover()}
                          >
                            {t["com.myoxus.database.conflict.reload"]()}
                          </Button>
                        ) : null}
                      </Notice>
                    ) : null}
                    {!descriptor ? (
                      <Stack>
                        {availability.status === "available" ? (
                          <FilterBar>
                            <Button
                              ref={recurrenceFallbackTrigger}
                              prefix={<RefreshCwIcon />}
                              variant="secondary"
                              disabled={
                                !assistanceOwner.server ||
                                !assistanceOwner.identity
                              }
                              onClick={() => {
                                recurrenceReturnFocusRef.current =
                                  recurrenceFallbackTrigger.current;
                                setRecurrenceOpen(true);
                              }}
                              data-testid="tasks-recurrences-fallback"
                            >
                              {t["com.myoxus.recurrence.manage"]()}
                            </Button>
                          </FilterBar>
                        ) : null}
                        <Notice tone="warning">
                          <Button onClick={() => void presentation.mutate()}>
                            {t.Retry()}
                          </Button>
                        </Notice>
                      </Stack>
                    ) : (
                      configured.groups.map((group) => (
                        <Stack key={group.id}>
                          {group.title ? (
                            <MyoxusText>
                              {assistantText(group.title, t.language)}
                            </MyoxusText>
                          ) : null}
                          {group.role === AssistantGroupRole.Filters &&
                          availability.status === "available"
                            ? (() => {
                                const removableChip = (
                                  chipKey: string,
                                  label: string,
                                  onRemove: () => void,
                                ) => (
                                  <FilterChip key={chipKey} active>
                                    <FilterChipSegment>
                                      {label}
                                    </FilterChipSegment>
                                    <IconButton
                                      aria-label={t["Remove special filter"]()}
                                      icon={<CloseIcon />}
                                      onClick={onRemove}
                                    />
                                  </FilterChip>
                                );
                                const activeFilterChips = [
                                  ...(nonDefaultLifecycle && lifecycle
                                    ? [
                                        removableChip(
                                          `lifecycle:${lifecycle}`,
                                          lifecycleChoices.find(
                                            (choice) =>
                                              choice.value === lifecycle,
                                          )?.label ?? lifecycle,
                                          () => update("lifecycle"),
                                        ),
                                      ]
                                    : []),
                                  ...Object.entries(additionalFilters).flatMap(
                                    ([key, filter]) =>
                                      activeFilters.has(filter)
                                        ? params
                                            .getAll(key)
                                            .filter((value) => {
                                              if (key === "blockedOnly")
                                                return value === "true";
                                              if (key === "due")
                                                return Boolean(
                                                  due && value === due,
                                                );
                                              if (key === "status")
                                                return Boolean(
                                                  effectiveStatusGroup &&
                                                  value ===
                                                    effectiveStatusGroup,
                                                );
                                              return value.length > 0;
                                            })
                                            .map((value) =>
                                              removableChip(
                                                `${key}:${value}`,
                                                filterLabel(key, value),
                                                () => {
                                                  const next =
                                                    new URLSearchParams(
                                                      view.location$.value
                                                        .search,
                                                    );
                                                  next.delete(key, value);
                                                  next.delete("after");
                                                  setParams(next);
                                                },
                                              ),
                                            )
                                        : [],
                                  ),
                                ];
                                return (
                                  <ListViewToolbar
                                    data-testid="tasks-filter-bar"
                                    scope={
                                      activeFilters.has(
                                        AssistantTaskFilter.Scope,
                                      ) && scopeSegmentChoices.length > 0 ? (
                                        <MyoxusSegmentedControl
                                          layout="inline"
                                          testId="tasks-scope-segmented"
                                          aria-label={t[
                                            "com.myoxus.database.tasks.scope"
                                          ]()}
                                          value={
                                            scope ??
                                            defaultScope ??
                                            scopeSegmentChoices[0]?.value
                                          }
                                          data={scopeSegmentChoices}
                                          onChange={(nextScope) =>
                                            update(
                                              "scope",
                                              nextScope === defaultScope
                                                ? undefined
                                                : nextScope,
                                            )
                                          }
                                        />
                                      ) : undefined
                                    }
                                    search={
                                      activeFilters.has(
                                        AssistantTaskFilter.Search,
                                      ) ? (
                                        <SearchInput
                                          ref={searchControl}
                                          aria-label={t[
                                            "com.myoxus.database.tasks.search"
                                          ]()}
                                          placeholder={t[
                                            "com.myoxus.database.tasks.search"
                                          ]()}
                                          value={params.get("search") || ""}
                                          onChange={(value) =>
                                            update("search", value)
                                          }
                                        />
                                      ) : undefined
                                    }
                                    filters={
                                      <TaskFilterPopover
                                        activeFilters={activeFilters}
                                        activeCount={activePopoverFilterCount}
                                        lifecycle={lifecycle}
                                        lifecycleChoices={lifecycleChoices}
                                        onChangeLifecycle={changeLifecycle}
                                        due={due}
                                        onChangeDue={(nextDue) =>
                                          update("due", nextDue)
                                        }
                                        projectIds={projectIds}
                                        projects={projects}
                                        destinationsLoading={
                                          destinationsRead.isLoading
                                        }
                                        destinationsLoadingMore={
                                          destinationsRead.isLoadingMore
                                        }
                                        destinationsError={Boolean(
                                          destinationsRead.error,
                                        )}
                                        destinationsNextCursor={
                                          destinationsRead.nextCursor
                                        }
                                        onToggleProject={toggleProjectFilter}
                                        onClearProjects={() =>
                                          update("projectId")
                                        }
                                        onLoadMoreProjects={() =>
                                          void destinationsRead.loadMore()
                                        }
                                        onRetryProjects={() =>
                                          void destinationsRead.mutate()
                                        }
                                        assigneeId={input.assigneeId}
                                        onChangeAssignee={(nextAssignee) =>
                                          update("assigneeId", nextAssignee)
                                        }
                                        statusGroup={effectiveStatusGroup}
                                        onChangeStatusGroup={(nextStatus) =>
                                          update("status", nextStatus)
                                        }
                                        blockedOnly={input.blockedOnly}
                                        onChangeBlockedOnly={(checked) =>
                                          update(
                                            "blockedOnly",
                                            checked ? "true" : undefined,
                                          )
                                        }
                                        hasActiveFilters={hasActiveFilterParam}
                                        onReset={resetFilters}
                                      />
                                    }
                                    sort={
                                      <Select
                                        contentSized
                                        aria-label={t[
                                          "com.myoxus.database.index.sort.label"
                                        ]()}
                                        data={[
                                          {
                                            value: DatabaseTaskSort.Due,
                                            label:
                                              t[
                                                "com.myoxus.database.property.due"
                                              ](),
                                          },
                                          {
                                            value: DatabaseTaskSort.Priority,
                                            label:
                                              t[
                                                "com.myoxus.database.tasks.sort-priority"
                                              ](),
                                          },
                                          {
                                            value: DatabaseTaskSort.Project,
                                            label:
                                              t[
                                                "com.myoxus.database.tasks.sort-project"
                                              ](),
                                          },
                                          {
                                            value:
                                              DatabaseTaskSort.PriorityProject,
                                            label:
                                              t[
                                                "com.myoxus.database.tasks.sort-priority-project"
                                              ](),
                                          },
                                        ]}
                                        value={sort}
                                        onChange={(value) => {
                                          if (!value) return;
                                          update(
                                            "sort",
                                            value === DatabaseTaskSort.Due
                                              ? undefined
                                              : value,
                                          );
                                        }}
                                      />
                                    }
                                    meta={
                                      isRefreshing ? (
                                        <Group data-testid="tasks-refreshing">
                                          <Loading />
                                        </Group>
                                      ) : undefined
                                    }
                                    activeFilters={
                                      activeFilterChips.length ? (
                                        <FilterBar>
                                          {activeFilterChips}
                                          <Button
                                            variant="plain"
                                            size="sm"
                                            onClick={resetFilters}
                                            data-testid="tasks-active-filters-reset"
                                          >
                                            {t[
                                              "com.myoxus.database.view.clear-filters"
                                            ]()}
                                          </Button>
                                        </FilterBar>
                                      ) : undefined
                                    }
                                  />
                                );
                              })()
                            : null}
                          {group.role === AssistantGroupRole.Inventory
                            ? renderInventory(
                                group.controls.flatMap((control) =>
                                  control.kind ===
                                    AssistantControlKind.TaskSummary &&
                                  control.value
                                    ? [control.value]
                                    : [],
                                ),
                              )
                            : null}
                        </Stack>
                      ))
                    )}
                  </Stack>
                )}
              </PageContentRail>
            </Scrollable.Viewport>
          </ViewBody>
          {lifecycleAction.modal}
          {availability.status === "available" ? (
            <TaskRecurrenceManager
              open={recurrenceOpen}
              onOpenChange={setRecurrenceOpen}
              returnFocusRef={recurrenceReturnFocusRef}
              hideTrigger
              onOpenTask={(databaseId, rowId) => openTask(databaseId, rowId)}
              onChanged={async () => {
                await refresh();
              }}
            />
          ) : null}
          {canCreate && availability.status === "available" ? (
            <NewTaskModal
              key={`${identity}:${lastCreatedRowId ?? "draft"}`}
              open={creationOpen}
              scope={input.scope}
              projects={projects}
              destinationsUnavailable={
                !destinationsRead.defaultDestination ||
                destinationsRead.defaultDestination.managedSchema.readiness !==
                  "Ready"
              }
              onLoadMoreProjects={
                destinationsRead.nextCursor
                  ? () => void destinationsRead.loadMore()
                  : undefined
              }
              projectsLoading={projectsLoading}
              projectsError={Boolean(projectsError)}
              onRetryProjects={() => void retryProjects()}
              returnToHome={creationOrigin === "home"}
              initialProjectId={
                input.projectIds.length === 1 ? input.projectIds[0] : undefined
              }
              returnFocusRef={creationTrigger}
              onClose={() => {
                setCreationOpen(false);
                if (creationOrigin === "home")
                  workbench.open(
                    taskCreationReturnRoute(
                      creationReturn.path,
                      creationReturn.scroll,
                    ),
                    { at: "active", replaceHistory: true },
                  );
              }}
              onOpenProject={(databaseId) => {
                setCreationOpen(false);
                workbench.open(`/databases/${databaseId}`, { at: "new-tab" });
              }}
              onOpenTask={(task) => {
                setCreationOpen(false);
                workbench.open(
                  `/databases/${task.databaseId}?${new URLSearchParams({ rowId: task.rowId })}`,
                  { at: "new-tab" },
                );
              }}
              onCreated={(task) => {
                setLastCreatedRowId(task.rowId);
                setCreationOpen(false);
                void Promise.allSettled([mutate()]);
                if (creationOrigin === "home") {
                  const next = new URLSearchParams(view.location$.value.search);
                  // Keep the confirmed result attached to the original Home entry.
                  next.set("origin", "home");
                  next.set("returnTo", creationReturn.path);
                  if (creationReturn.scroll !== null)
                    next.set("returnScroll", creationReturn.scroll);
                  next.delete("returnRowId");
                  openTask(
                    task.databaseId,
                    task.rowId,
                    creationTrigger.current,
                    false,
                    next,
                  );
                  notify.success({
                    title: t["com.myoxus.database.tasks.created"]({
                      title: task.title,
                    }),
                  });
                  return;
                }
                notify.success({
                  title: t["com.myoxus.database.tasks.created"]({
                    title: task.title,
                  }),
                  actions: [
                    {
                      label: t["com.myoxus.database.row.open-details"](),
                      onClick: () =>
                        openTask(
                          task.databaseId,
                          task.rowId,
                          creationTrigger.current,
                          false,
                        ),
                    },
                  ],
                });
              }}
            />
          ) : null}
          {canCreate && availability.status === "available" ? (
            <DocumentReviewRequestModal
              open={reviewRequestOpen}
              onOpenChange={setReviewRequestOpen}
              returnFocusRef={reviewRequestTrigger}
            />
          ) : null}
        </>
      )}
    </ContextDocumentAssistance>
  );
}
export function Component() {
  return (
    <DatabaseConflictProvider>
      <TasksPage />
    </DatabaseConflictProvider>
  );
}
