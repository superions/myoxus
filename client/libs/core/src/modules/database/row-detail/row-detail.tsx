// SPDX-License-Identifier: AGPL-3.0-or-later

import { GuardService } from "@myoxus/core/modules/permissions";
import { useLiveData, useService } from "@myoxus/infra";
import { ContextDocumentAssistanceSubmenu } from "../assistance/context-documents";
import {
  DocumentReviewTaskCard,
  openDocumentReviewMutationGuard,
} from "../assistance/document-review";
import { TaskRecurrenceControl } from "../../recurrence/task-recurrence";
import { InlineMemberList } from "@myoxus/core/components/member-selector";
import { isWorkspaceTagColorRole } from "@myoxus/core/modules/tag";
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import {
  AssistantContext,
  AssistantControlKind,
  AssistantGroupRole,
  DatabaseFieldKind,
  DatabaseProfileKind,
  DatabaseStatusGroup,
  DocumentReviewLifecycleState,
  DocumentReviewTaskRole,
  databaseRowActivityQuery,
  deleteDatabaseRowMutation,
  type DocumentReviewFragmentFragment,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  ActivityIcon,
  AlignLeftIcon,
  BanIcon,
  BookmarkIcon,
  CalendarDaysIcon,
  ClockIcon,
  DocsIcon,
  EyeIcon,
  FileIcon,
  FlagPanelIcon,
  GitBranchIcon,
  LayersIcon,
  LinkIcon,
  MoreHorizontalIcon,
  MoveToIcon,
  OpenInNewIcon,
  PlusIcon,
  TagIcon,
  TrashIcon,
  UserIcon,
} from "@myoxus/icons/react";
import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Box,
  Button,
  Checkbox,
  DataList,
  Drawer,
  EmptyState,
  FormRow,
  Group,
  IconButton,
  InlineContentTrigger,
  FormSelect,
  Loading,
  Menu,
  MenuItem,
  MenuPanel,
  MenuSectionLabel,
  MenuSeparator,
  MyoxusText,
  Notice,
  notify,
  RichTextInput,
  Stack,
  SurfaceListText,
  Tooltip,
  useConfirmModal,
} from "@myoxus/ui-facade";
import {
  createContext,
  Fragment,
  type Ref,
  type RefObject,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  DatabaseCellEditor,
  DatabaseTagBadges,
  stringArrayCellValue,
} from "../cells";
import {
  DatabaseRichTextCell,
  type DatabaseRichTextCellHandle,
  type DatabaseRichTextValue,
} from "../cells/rich-text-cell";
import {
  formatCellValue,
  getCellPrimitiveValue,
  getCellValue,
  getSelectOptions,
} from "../model";
import { useDatabaseConflictController } from "../presence";
import { DatabasePresenceTarget } from "../presence/database-presence-target";
import { executeRevisionMutation } from "../presence/execute-revision-mutation";
import { DatabaseActivityList, ROW_ACTIVITY_I18N_KEYS } from "../row-activity";
import type { DatabaseChangeHandler } from "../shared";
import type {
  DatabaseField,
  DatabaseRecord,
  DatabaseRowRecord,
} from "../types";
import { useTaskIdentity } from "../tasks/use-workspace-tasks";
import { useTaskFreshness } from "../tasks/use-task-freshness";
import { databaseManagedCapabilities, managedTaskFields } from "../managed";
import {
  databaseFieldDisplayName,
  databaseOptionDisplayName,
  tryTaskOptionDisplayName,
} from "../presentation/task-labels";
import { TaskMoveModal } from "../tasks/task-move-modal";
import type { TaskMoveRetentionSlot } from "../tasks/task-move-controller";
import { openDatabaseDialogAfterMenuClose } from "../view-controls";
import {
  TaskFollowMenuItem,
  TaskFollowToggleButton,
} from "./task-follow-menu-item";
import { DatabaseTaskRelationsSection } from "./task-relations-section";
import { DatabaseTaskBlockingSection } from "./task-blocking-section";
import { DatabaseRowSource } from "./row-source";
import {
  TaskDetailNavigationContext,
  type TaskDetailEditorIntent,
  type TaskDetailEditSession,
} from "./task-navigation";
import {
  hasMeaningfulTaskValue,
  resolveDatabaseRowFieldLayout,
} from "./field-role-resolver";
import { AssistantGroups } from "../presentation/renderer";
import { useAssistantPresentation } from "../presentation/use-assistant-presentation";
import { useAssistantPackage } from "../presentation/use-assistant-package";
import { useTaskStatusAction } from "../tasks/use-task-status-action";
import {
  DatabaseReminderControl,
  DatabaseReminderPresentation,
} from "../cells/reminder-control";

import {
  DatabaseRowContent,
  type DatabaseRowContentController,
  useDatabaseRowContentController,
} from "./row-content";

export type DatabaseRowDetailLoadState =
  "forbidden" | "loading" | "missing" | "unavailable";

export type DatabaseRowDetailContextValue = {
  canEdit: boolean;
  copyLink?: (row: DatabaseRowRecord) => void;
  open: (row: DatabaseRowRecord, trigger?: HTMLElement | null) => void;
  /** Explicit navigation may resolve a Row outside the current View window. */
  openById?: (rowId: string, trigger?: HTMLElement | null) => void;
};

export const DatabaseRowDetailContext =
  createContext<DatabaseRowDetailContextValue | null>(null);

export function useDatabaseRowDetail() {
  return useContext(DatabaseRowDetailContext);
}

// The detail keeps its guarded editor lifetime; its header menu only routes
// commands to that owner. List menus never mount another editor controller.
const TaskDetailCommands = createContext<{
  relationships: ReactNode;
  documents: ReactNode;
} | null>(null);

/** Notify the consumer after canonical readback, including confirmed Force. */
export function useDeleteDatabaseRowAction(
  databaseId: string,
  onChanged: DatabaseChangeHandler,
  onDeleted?: (rowId: string) => void,
) {
  const t = useI18n();
  const conflicts = useDatabaseConflictController();
  const mutation = useMutation({ mutation: deleteDatabaseRowMutation });
  return useCallback(
    (row: DatabaseRowRecord) => {
      const refreshDeletedRow = async () => {
        await onChanged({ kind: "row_deleted", target: { rowId: row.row.id } });
        onDeleted?.(row.row.id);
      };
      return executeRevisionMutation(
        conflicts,
        mutation.trigger,
        {
          databaseId,
          rowId: row.row.id,
          expectedEditRevision: row.row.editRevision,
        },
        {
          attemptedAction:
            row.row.rowKind === "task"
              ? t["com.myoxus.moveToTrash.title"]()
              : t["com.myoxus.database.row.delete"](),
          localValue: row.row.title,
          reloadLatest: () => onChanged(),
          afterSuccess: refreshDeletedRow,
        },
      );
    },
    [conflicts, databaseId, mutation.trigger, onChanged, onDeleted, t],
  );
}

export function DatabaseRowTitle({
  databaseId,
  onChanged,
  onInlineEditChange,
  onRequestInlineEdit,
  record,
  row,
  rows,
  titleField,
  viewId,
  displayLineClamp,
  withPresence = true,
}: {
  databaseId: string;
  onChanged: DatabaseChangeHandler;
  onInlineEditChange?: (editing: boolean) => void;
  onRequestInlineEdit?: (start: () => void) => void;
  record: DatabaseRecord;
  row: DatabaseRowRecord;
  rows: DatabaseRowRecord[];
  titleField: DatabaseField;
  viewId: string;
  displayLineClamp?: number | false;
  withPresence?: boolean;
}) {
  if (row.redacted) {
    return (
      <SurfaceListText kind="card-title" component="span">
        {row.row.title}
      </SurfaceListText>
    );
  }
  const editor = (
    <DatabaseCellEditor
      databaseId={databaseId}
      inlineDisplayLineClamp={displayLineClamp}
      field={titleField}
      record={record}
      row={row}
      rows={rows}
      onChanged={onChanged}
      onInlineEditChange={onInlineEditChange}
      onRequestInlineEdit={onRequestInlineEdit}
      inlineEditTrigger="click"
    />
  );
  return withPresence ? (
    <DatabasePresenceTarget rowId={row.row.id} viewId={viewId}>
      {editor}
    </DatabasePresenceTarget>
  ) : (
    editor
  );
}

export function DatabaseRowStateBadges({ row }: { row: DatabaseRowRecord }) {
  const t = useI18n();
  if (!row.redacted && !row.row.deletedAt) return null;
  return (
    <Group gap="xs" wrap="wrap">
      {row.redacted ? (
        <Badge tone="warning">{t["com.myoxus.database.row.redacted"]()}</Badge>
      ) : null}
      {row.row.deletedAt ? (
        <Badge tone="neutral">
          {t["com.myoxus.documentGraph.state.deleted"]()}
        </Badge>
      ) : null}
    </Group>
  );
}

export function DatabaseRowActionMenu({
  onCopyLink,
  onDelete,
  row,
  showOpenDetails = true,
  record,
  onChanged,
  canEdit: canEditOverride,
  additionalItems,
}: {
  onCopyLink?: () => void;
  onDelete?: () => void;
  additionalItems?: ReactNode;
  row: DatabaseRowRecord;
  showOpenDetails?: boolean;
  record?: DatabaseRecord;
  onChanged?: DatabaseChangeHandler;
  canEdit?: boolean;
}) {
  const t = useI18n();
  const detail = useDatabaseRowDetail();
  const commands = useContext(TaskDetailCommands);
  const navigation = useContext(TaskDetailNavigationContext);
  const canEdit = canEditOverride ?? detail?.canEdit ?? true;
  const copyLink =
    onCopyLink ?? (detail?.copyLink ? () => detail.copyLink?.(row) : undefined);
  const managedTask = Boolean(
    record?.managedSchema && row.row.rowKind === "task",
  );
  const presentation = useAssistantPackage(
    AssistantContext.TaskDetail,
    managedTask,
  );
  const controls =
    presentation.descriptor?.presentation.steps.flatMap((step) =>
      step.groups.flatMap((group) => group.controls),
    ) ?? [];
  const allows = (kind: AssistantControlKind) =>
    !managedTask || controls.some((control) => control.kind === kind);
  const taskTitleField = record
    ? managedTaskFields(record)?.get("task.title")
    : undefined;
  const triggerRef = useRef<HTMLButtonElement>(null);
  const [moveOpen, setMoveOpen] = useState(false);
  const moveRetention = useRef<TaskMoveRetentionSlot["current"]>(undefined);
  const openDetailDialog = (open: () => void) =>
    openDatabaseDialogAfterMenuClose(() => {
      if (navigation?.requestLeave) navigation.requestLeave(open);
      else open();
    });
  const canMove = Boolean(
    record &&
    databaseManagedCapabilities(record).workspaceTasks &&
    databaseManagedCapabilities(record).ready &&
    canEdit &&
    onChanged &&
    row.row.rowKind === "task" &&
    !row.row.deletedAt &&
    !row.redacted,
  );
  const renderActionMenu = (followItem: ReactNode) => {
    const hasPrimaryActions = Boolean(
      additionalItems ||
      followItem ||
      canMove ||
      (detail && showOpenDetails) ||
      copyLink,
    );
    const hasRelationships = Boolean(commands?.relationships);
    const hasDocuments = Boolean(commands?.documents);
    const hasDelete = Boolean(
      onDelete && canEdit && allows(AssistantControlKind.RowLifecycle),
    );
    const hasFollowingSections = hasRelationships || hasDocuments || hasDelete;
    return (
      <Menu
        contentOptions={{ align: "end" }}
        items={
          <MenuPanel data-testid="database-row-action-panel">
            {managedTask && hasPrimaryActions ? (
              <MenuSectionLabel>
                {t["com.myoxus.common.task-actions"]()}
              </MenuSectionLabel>
            ) : null}
            {additionalItems}
            {followItem}
            {canMove ? (
              <MenuItem
                prefixIcon={<MoveToIcon />}
                data-testid="task-move-to-project"
                onSelect={() => openDetailDialog(() => setMoveOpen(true))}
              >
                {t["com.myoxus.database.tasks.move-to-project"]()}
              </MenuItem>
            ) : null}
            {detail && showOpenDetails ? (
              <MenuItem
                prefixIcon={<OpenInNewIcon />}
                onSelect={() => detail.open(row, triggerRef.current)}
              >
                {t["com.myoxus.database.row.open-details"]()}
              </MenuItem>
            ) : null}
            {copyLink ? (
              <MenuItem prefixIcon={<LinkIcon />} onSelect={copyLink}>
                {t["com.myoxus.database.view.copy-link"]()}
              </MenuItem>
            ) : null}
            {managedTask &&
            record &&
            taskTitleField &&
            !row.redacted &&
            !row.row.deletedAt ? (
              <ContextDocumentAssistanceSubmenu
                separatorBefore={hasPrimaryActions}
                separatorAfter={!hasPrimaryActions && hasFollowingSections}
                target={{
                  databaseId: record.database.id,
                  taskId: row.row.id,
                  title: formatCellValue(row, taskTitleField, t.language),
                  projectId: databaseManagedCapabilities(record).workspaceTasks
                    ? undefined
                    : record.database.id,
                  returnFocusRef: triggerRef,
                }}
                label={t["com.myoxus.assistance.assistants"]()}
                testId="database-row-assistants-submenu"
              />
            ) : null}
            {hasRelationships ? (
              <>
                {hasPrimaryActions ? <MenuSeparator /> : null}
                <MenuSectionLabel>
                  {t["com.myoxus.common.relationships"]()}
                </MenuSectionLabel>
                {commands?.relationships}
              </>
            ) : null}
            {hasDocuments ? (
              <>
                {hasPrimaryActions || hasRelationships ? (
                  <MenuSeparator />
                ) : null}
                <MenuSectionLabel>
                  {t["com.myoxus.common.document-actions"]()}
                </MenuSectionLabel>
                {commands?.documents}
              </>
            ) : null}
            {hasDelete ? (
              <Fragment>
                {hasPrimaryActions || hasRelationships || hasDocuments ? (
                  <MenuSeparator />
                ) : null}
                <MenuItem
                  type="danger"
                  prefixIcon={<TrashIcon />}
                  onSelect={onDelete}
                >
                  {managedTask
                    ? t["com.myoxus.moveToTrash.title"]()
                    : t["com.myoxus.database.row.delete"]()}
                </MenuItem>
              </Fragment>
            ) : null}
          </MenuPanel>
        }
      >
        <IconButton
          ref={triggerRef}
          aria-label={
            managedTask
              ? t["com.myoxus.common.task-actions"]()
              : t["com.myoxus.database.row.menu"]()
          }
          data-testid="database-row-action-menu"
        >
          <MoreHorizontalIcon />
        </IconButton>
      </Menu>
    );
  };
  const promoteFollowToggle = Boolean(managedTask && !showOpenDetails);
  return (
    <>
      {promoteFollowToggle ? (
        <Group gap="2xs" wrap="nowrap" align="center">
          <TaskFollowToggleButton
            enabled={allows(AssistantControlKind.Follow)}
            record={record}
            row={row}
            canEdit={canEdit}
            onChanged={onChanged}
          />
          {renderActionMenu(null)}
        </Group>
      ) : (
        <TaskFollowMenuItem
          enabled={allows(AssistantControlKind.Follow)}
          record={record}
          row={row}
          canEdit={canEdit}
          onChanged={onChanged}
        >
          {(followItem) => renderActionMenu(followItem)}
        </TaskFollowMenuItem>
      )}
      {moveOpen && record && onChanged ? (
        <TaskMoveModal
          record={record}
          row={row}
          retention={moveRetention}
          onChanged={onChanged}
          onClose={() => setMoveOpen(false)}
          returnFocusRef={triggerRef}
        />
      ) : null}
    </>
  );
}

export function DatabaseViewFieldValues({
  autoFocus = false,
  databaseId,
  fields,
  onChanged,
  record,
  row,
  rows,
  showLabels,
  readonly = false,
  compact = false,
  expandedEditors = false,
  valuesOnly = false,
  onInlineEditChange,
  richTextHandleRef,
  onRichTextDraftStateChange,
  onEditSessionChange,
  dueOpenRequest,
  onDueCancel,
  roleByFieldId,
  beforeCommitField,
}: {
  autoFocus?: boolean;
  databaseId: string;
  fields: DatabaseField[];
  onChanged: DatabaseChangeHandler;
  record: DatabaseRecord;
  row: DatabaseRowRecord;
  rows: DatabaseRowRecord[];
  showLabels?: boolean;
  readonly?: boolean;
  /** Read-only summaries retain full values in the canonical detail and tooltip. */
  compact?: boolean;
  expandedEditors?: boolean;
  valuesOnly?: boolean;
  onInlineEditChange?: (editing: boolean) => void;
  richTextHandleRef?: Ref<DatabaseRichTextCellHandle>;
  onRichTextDraftStateChange?: (state: {
    dirty: boolean;
    pending: boolean;
  }) => void;
  onEditSessionChange?: (session: TaskDetailEditSession | null) => void;
  dueOpenRequest?: number;
  onDueCancel?: () => void;
  roleByFieldId?: ReadonlyMap<string, DatabaseRecord["fieldRoles"][number]>;
  beforeCommitField?: (field: DatabaseField) => Promise<boolean>;
}) {
  const t = useI18n();
  const regionalPreferences = useRegionalPreferences();
  if (row.redacted) {
    return (
      <MyoxusText tone="secondary">
        {t["com.myoxus.database.row.redacted"]()}
      </MyoxusText>
    );
  }
  return (
    <Stack gap="xs">
      {fields.map((field) => {
        const semanticRoleKey = roleByFieldId?.get(field.id)?.roleKey;
        const fieldName = databaseFieldDisplayName(t, record, row, field);
        const hasReadonlySemanticControl =
          semanticRoleKey === "task.progress" ||
          semanticRoleKey === "task.priority" ||
          semanticRoleKey === "task.complexity" ||
          semanticRoleKey === "task.parent" ||
          (record.database.profileKind === DatabaseProfileKind.Project &&
            row.row.rowKind === "task" &&
            field.fieldType === DatabaseFieldKind.DateTime);
        // Project role requiredness protects the schema role from deletion; it
        // does not make every task cell mandatory.
        const missingRequiredValue =
          field.required && !semanticRoleKey && !getCellValue(row, field.id);
        const primitive = getCellPrimitiveValue(row, field);
        const memberIds =
          field.fieldType === DatabaseFieldKind.User
            ? typeof primitive === "string" && primitive
              ? [primitive]
              : []
            : field.fieldType === DatabaseFieldKind.Users
              ? stringArrayCellValue(primitive)
              : null;
        const unavailable = t["com.myoxus.template-list.unavailable"]();
        const optionIds =
          field.fieldType === DatabaseFieldKind.MultiSelect
            ? stringArrayCellValue(primitive)
            : typeof primitive === "string" && primitive
              ? [primitive]
              : [];
        const options = getSelectOptions(field);
        const optionLabel = (
          option: { id: string; name: string } | undefined,
        ) =>
          option
            ? databaseOptionDisplayName(t, record, row, field, option)
            : unavailable;
        const selectedOptions = optionIds.map((id) =>
          options.find((option) => option.id === id),
        );
        let formatted = formatCellValue(
          row,
          field,
          t.language,
          { checkboxTrue: t["com.myoxus.database.cell.checked"]() },
          regionalPreferences,
        );
        if (field.fieldType === DatabaseFieldKind.Relation) {
          const targets = new Map(
            (getCellValue(row, field.id)?.value.relationTargets ?? []).map(
              (target) => [target.rowId, target],
            ),
          );
          formatted = stringArrayCellValue(primitive)
            .map((id) => {
              const target = targets.get(id);
              return target && !target.deleted && !target.redacted
                ? (target.title ?? "")
                : unavailable;
            })
            .join(", ");
        }
        if (
          [
            DatabaseFieldKind.Select,
            DatabaseFieldKind.Status,
            DatabaseFieldKind.MultiSelect,
          ].includes(field.fieldType)
        ) {
          formatted = selectedOptions
            .map((option) => optionLabel(option))
            .join(", ");
        }
        return (
          <Stack key={field.id} gap="xs">
            {showLabels ? (
              <MyoxusText tone="secondary" typographySlot="body-small">
                {fieldName}
              </MyoxusText>
            ) : null}
            {readonly &&
            !compact &&
            field.fieldType === DatabaseFieldKind.RichText ? (
              <DatabaseRichTextCell
                expanded
                fieldName={fieldName}
                readOnly
                value={
                  getCellPrimitiveValue(row, field) as DatabaseRichTextValue
                }
              />
            ) : readonly && memberIds ? (
              memberIds.length ? (
                <InlineMemberList members={memberIds} />
              ) : (
                <MyoxusText typographySlot="body-small" tone="secondary">
                  {semanticRoleKey === "task.assignees"
                    ? t["com.myoxus.database.kanban.unassigned"]()
                    : t["com.myoxus.database.cell.empty"]()}
                </MyoxusText>
              )
            ) : readonly && field.fieldType === DatabaseFieldKind.Tags ? (
              <DatabaseTagBadges tagIds={stringArrayCellValue(primitive)} />
            ) : readonly &&
              compact &&
              [
                DatabaseFieldKind.Select,
                DatabaseFieldKind.Status,
                DatabaseFieldKind.MultiSelect,
              ].includes(field.fieldType) ? (
              selectedOptions.length ? (
                <Group wrap="wrap">
                  {selectedOptions.map((option, index) => (
                    <Badge
                      key={optionIds[index]}
                      tagColorRole={
                        isWorkspaceTagColorRole(option?.colorRole)
                          ? option.colorRole
                          : undefined
                      }
                    >
                      {optionLabel(option)}
                    </Badge>
                  ))}
                </Group>
              ) : (
                <MyoxusText typographySlot="body-small">
                  {t["com.myoxus.database.cell.empty"]()}
                </MyoxusText>
              )
            ) : readonly && (valuesOnly || !hasReadonlySemanticControl) ? (
              <Tooltip
                content={compact ? formatted : undefined}
                events={{ hover: true, focus: true, touch: false }}
              >
                <MyoxusText
                  tone="primary"
                  typographySlot="body-small"
                  lineClamp={compact ? 2 : undefined}
                >
                  {formatted || t["com.myoxus.database.cell.empty"]()}
                </MyoxusText>
              </Tooltip>
            ) : (
              <DatabaseCellEditor
                autoFocus={autoFocus}
                databaseId={databaseId}
                field={field}
                record={record}
                row={row}
                rows={rows}
                onChanged={onChanged}
                expanded={expandedEditors}
                onInlineEditChange={onInlineEditChange}
                richTextHandleRef={richTextHandleRef}
                onRichTextDraftStateChange={onRichTextDraftStateChange}
                onEditSessionChange={onEditSessionChange}
                dueOpenRequest={dueOpenRequest}
                onDueCancel={onDueCancel}
                readonly={readonly}
                semanticRoleKey={semanticRoleKey}
                beforeCommit={
                  beforeCommitField ? () => beforeCommitField(field) : undefined
                }
              />
            )}
            {missingRequiredValue && !(readonly && compact) ? (
              <MyoxusText
                tone="danger"
                typographySlot="body-small"
                data-testid="database-required-field-error"
              >
                {t["com.myoxus.page-properties.property.required"]()}
              </MyoxusText>
            ) : null}
          </Stack>
        );
      })}
    </Stack>
  );
}

type DatabaseRowDetailBodyProps = {
  activityOpen: boolean;
  canEdit: boolean;
  contentController: DatabaseRowContentController;
  databaseId: string;
  includeTitle: boolean;
  headerActions?: ReactNode;
  restoreAction?: ReactNode;
  onActivityOpenChange: (open: boolean) => void;
  onChanged: DatabaseChangeHandler;
  /** Runs after an admitted managed presentation has mounted its native editors. */
  onPresentationReady?: () => void;
  focusDue?: number;
  focusReview?: number;
  onReviewFocused?: (request: number) => void;
  onOpenTask?: (databaseId: string, rowId: string) => void;
  record: DatabaseRecord;
  row: DatabaseRowRecord;
  rows: DatabaseRowRecord[];
  viewId: string;
  workspaceId: string;
};

const ROW_ACTIVITY_QUERY_CONFIG = {
  suspense: false,
  suppressErrorNotification: true,
} as const;

/** Only the open Task activity owner consumes DB-scoped hints, including
 * bulk summaries without a Row target. Canonical reads own ACL and errors.
 */
function TaskActivityFreshness({
  databaseId,
  workspaceId,
  refresh,
}: {
  databaseId: string;
  workspaceId: string;
  refresh: () => Promise<unknown>;
}) {
  const owner = useTaskIdentity();
  useTaskFreshness(
    {
      ...owner,
      identity: owner.workspace.id === workspaceId ? owner.identity : null,
    },
    refresh,
    (message) =>
      message.workspaceId === workspaceId && message.databaseId === databaseId,
  );
  return null;
}

function DatabaseRowActivityPanel({
  active,
  taskDatabaseId,
  rowId,
  workspaceId,
}: {
  active: boolean;
  taskDatabaseId?: string;
  rowId: string;
  workspaceId: string;
}) {
  const t = useI18n();
  const { data, error, isLoading, mutate } = useQuery(
    active
      ? {
          query: databaseRowActivityQuery,
          variables: { rowId, skip: 0, take: 50, workspaceId },
        }
      : undefined,
    ROW_ACTIVITY_QUERY_CONFIG,
  );
  const entries = (data?.workspace?.databaseRowActivity ?? []).map((entry) => ({
    actorDisplayName: entry.actorDisplayName ?? null,
    actorUserId: entry.actorUserId ?? null,
    createdAt: entry.createdAt,
    eventType: entry.eventType,
    id: entry.id,
    payload:
      entry.payload && typeof entry.payload === "object"
        ? (entry.payload as Readonly<Record<string, unknown>>)
        : null,
  }));
  return (
    <>
      {active && taskDatabaseId ? (
        <TaskActivityFreshness
          databaseId={taskDatabaseId}
          workspaceId={workspaceId}
          refresh={() => mutate()}
        />
      ) : null}
      {error ? (
        <EmptyState
          title={t["com.myoxus.common.operation-failed"]()}
          cta={<Button onClick={() => void mutate()}>{t["Retry"]()}</Button>}
        />
      ) : (
        <DatabaseActivityList
          emptyDescription={t[
            "com.myoxus.database.activity.drawer-empty-description"
          ]()}
          emptyTitle={t["com.myoxus.database.activity.drawer-empty"]()}
          entries={entries}
          label={t["com.myoxus.database.row_menu.view-activity"]()}
          loading={isLoading}
          resolveEventTypeLabel={(eventType) =>
            ROW_ACTIVITY_I18N_KEYS[
              eventType as keyof typeof ROW_ACTIVITY_I18N_KEYS
            ] ?? null
          }
          testIdPrefix="database-row-activity"
        />
      )}
    </>
  );
}

function DatabaseRowDetailBody(props: DatabaseRowDetailBodyProps) {
  return props.record.database.profileKind === DatabaseProfileKind.Project &&
    props.row.row.rowKind === "task" ? (
    <ManagedDatabaseRowDetailBody
      key={`${props.databaseId}:${props.row.row.id}`}
      {...props}
    />
  ) : (
    <GenericDatabaseRowDetailBody {...props} />
  );
}

function effectiveStatusGroup(
  status: { group?: DatabaseStatusGroup | null } | null | undefined,
): DatabaseStatusGroup | null {
  return status?.group ?? null;
}

const TASK_DETAIL_DATA_LIST_STYLES = {
  root: {
    display: "grid",
    gridTemplateColumns: "fit-content(40%) minmax(0, 1fr)",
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

function classifyTaskAddFieldGroup(
  field: DatabaseField,
  role: string | undefined,
): "planning" | "classification" | "content-references" {
  switch (role) {
    case "task.dueDate":
    case "task.startDate":
    case "task.effort":
    case "task.cost":
    case "task.progress":
    case "task.owner":
    case "task.assignees":
    case "task.watchers":
      return "planning";
    case "task.priority":
    case "task.complexity":
    case "task.tags":
    case "task.phase":
    case "task.milestone":
      return "classification";
    case "task.description":
    case "task.acceptanceCriteria":
    case "task.document":
    case "task.attachments":
    case "task.dependencies":
      return "content-references";
    default:
      break;
  }
  switch (field.fieldType) {
    case DatabaseFieldKind.DateTime:
    case DatabaseFieldKind.User:
    case DatabaseFieldKind.Users:
      return "planning";
    case DatabaseFieldKind.Select:
    case DatabaseFieldKind.MultiSelect:
    case DatabaseFieldKind.Tags:
    case DatabaseFieldKind.Checkbox:
    case DatabaseFieldKind.Number:
      return "classification";
    default:
      return "content-references";
  }
}

function taskAddFieldIcon(
  field: DatabaseField,
  role: string | undefined,
): ReactNode {
  switch (role) {
    case "task.dueDate":
    case "task.startDate":
      return <CalendarDaysIcon />;
    case "task.effort":
    case "task.cost":
      return <ClockIcon />;
    case "task.progress":
      return <ActivityIcon />;
    case "task.owner":
    case "task.assignees":
      return <UserIcon />;
    case "task.watchers":
      return <EyeIcon />;
    case "task.priority":
      return <FlagPanelIcon />;
    case "task.complexity":
      return <LayersIcon />;
    case "task.tags":
      return <TagIcon />;
    case "task.phase":
    case "task.milestone":
      return <BookmarkIcon />;
    case "task.description":
    case "task.acceptanceCriteria":
      return <AlignLeftIcon />;
    case "task.document":
      return <DocsIcon />;
    case "task.attachments":
      return <FileIcon />;
    case "task.dependencies":
      return <GitBranchIcon />;
    default:
      break;
  }
  switch (field.fieldType) {
    case DatabaseFieldKind.DateTime:
      return <CalendarDaysIcon />;
    case DatabaseFieldKind.User:
    case DatabaseFieldKind.Users:
      return <UserIcon />;
    case DatabaseFieldKind.Tags:
      return <TagIcon />;
    case DatabaseFieldKind.Select:
    case DatabaseFieldKind.MultiSelect:
      return <FlagPanelIcon />;
    case DatabaseFieldKind.Url:
      return <LinkIcon />;
    case DatabaseFieldKind.Relation:
      return <GitBranchIcon />;
    case DatabaseFieldKind.Files:
      return <FileIcon />;
    case DatabaseFieldKind.RichText:
      return <AlignLeftIcon />;
    default:
      return <LayersIcon />;
  }
}

function ManagedDatabaseRowDetailBody({
  activityOpen,
  canEdit: mayEdit,
  contentController,
  databaseId,
  includeTitle,
  headerActions,
  restoreAction,
  onActivityOpenChange,
  onChanged,
  onPresentationReady,
  focusDue,
  focusReview,
  onReviewFocused,
  onOpenTask,
  record,
  row,
  rows,
  viewId,
  workspaceId,
}: DatabaseRowDetailBodyProps) {
  const t = useI18n();
  const regionalPreferences = useRegionalPreferences();
  const { openConfirmModal, closeConfirmModal } = useConfirmModal();
  const editorIdentity = useTaskIdentity().identity;
  const canCreate = useLiveData(
    useService(GuardService).can$("Workspace_CreateDoc"),
  );
  const canEdit = mayEdit && !row.row.deletedAt && !row.redacted;
  const [focusDecisionToken, setFocusDecisionToken] = useState(0);
  const lastExternalFocusRef = useRef<number | undefined>(undefined);
  const pendingExternalFocusRef = useRef<number | null>(null);
  const aliveRef = useRef(true);
  const identityRef = useRef(editorIdentity);
  identityRef.current = editorIdentity;
  const canEditRef = useRef(canEdit);
  canEditRef.current = canEdit;
  const rowIdRef = useRef(row.row.id);
  rowIdRef.current = row.row.id;
  const assigneeGuardOpenRef = useRef(false);
  const assigneeGuardCancelRef = useRef<(() => void) | null>(null);

  const reviewLookupExpected = !row.redacted && !row.row.deletedAt;
  const createReviewDeferred = (initiallySettled: boolean) => {
    let resolveFn: (
      review: DocumentReviewFragmentFragment | null,
    ) => void = () => {};
    const promise = initiallySettled
      ? Promise.resolve<DocumentReviewFragmentFragment | null>(null)
      : new Promise<DocumentReviewFragmentFragment | null>((resolve) => {
          resolveFn = resolve;
        });
    return {
      settled: initiallySettled,
      review: null as DocumentReviewFragmentFragment | null,
      promise,
      resolve: resolveFn,
    };
  };
  const reviewStateRef = useRef(createReviewDeferred(!reviewLookupExpected));
  const reviewLookupKey = JSON.stringify([
    editorIdentity,
    row.row.id,
    databaseId,
    reviewLookupExpected,
  ]);
  const reviewLookupKeyRef = useRef(reviewLookupKey);
  // Synchronously reset before child DocumentReviewDecisionView effects fire
  // so an immediate `!canLoad` child callback can never settle an outdated deferred.
  if (reviewLookupKeyRef.current !== reviewLookupKey) {
    reviewLookupKeyRef.current = reviewLookupKey;
    if (!reviewStateRef.current.settled) {
      reviewStateRef.current.settled = true;
      reviewStateRef.current.resolve(null);
    }
    reviewStateRef.current = createReviewDeferred(!reviewLookupExpected);
  }

  useEffect(() => {
    if (focusReview && focusReview !== lastExternalFocusRef.current) {
      lastExternalFocusRef.current = focusReview;
      pendingExternalFocusRef.current = focusReview;
      setFocusDecisionToken((currentToken) => currentToken + 1);
    }
  }, [focusReview]);

  useEffect(() => {
    return () => {
      if (!reviewStateRef.current.settled) {
        reviewStateRef.current.settled = true;
        reviewStateRef.current.resolve(null);
      }
    };
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      if (assigneeGuardCancelRef.current) {
        const cancelGuard = assigneeGuardCancelRef.current;
        assigneeGuardCancelRef.current = null;
        assigneeGuardOpenRef.current = false;
        cancelGuard();
      }
    };
  }, [editorIdentity, canEdit, row.row.id, databaseId]);

  const handleReviewLoaded = useCallback(
    (review: DocumentReviewFragmentFragment | null) => {
      reviewStateRef.current.review = review;
      if (!reviewStateRef.current.settled) {
        reviewStateRef.current.settled = true;
        reviewStateRef.current.resolve(review);
      }
    },
    [],
  );

  const resolveActiveReviewGuardTarget = useCallback(async () => {
    const capturedIdentity = identityRef.current;
    const capturedRowId = rowIdRef.current;
    const review = reviewStateRef.current.settled
      ? reviewStateRef.current.review
      : await reviewStateRef.current.promise;
    if (
      !aliveRef.current ||
      identityRef.current !== capturedIdentity ||
      rowIdRef.current !== capturedRowId ||
      !canEditRef.current
    ) {
      return null;
    }
    if (
      review &&
      review.reviewState === DocumentReviewLifecycleState.Pending &&
      review.reviewTaskId === capturedRowId
    ) {
      return {
        activeDocumentReviewRunId: review.run.id,
        documentReviewRole: DocumentReviewTaskRole.REVIEW,
      };
    }
    return undefined;
  }, []);
  const revision = JSON.stringify([
    row.row.editRevision,
    row.cellRevisions,
    record.managedSchema?.schemaRevision,
  ]);
  const presentation = useAssistantPresentation(
    AssistantContext.TaskDetail,
    databaseId,
    row.row.id,
    revision,
  );
  const catalog = useAssistantPackage(AssistantContext.TaskDetail);
  const [activeFieldId, setActiveFieldId] = useState<string | null>(null);
  const [dueOpenRequest, setDueOpenRequest] = useState(0);
  const fieldEditorRef = useRef<HTMLDivElement>(null);
  const addPropertyRef = useRef<HTMLButtonElement>(null);
  const propertyTrigger = useRef<HTMLElement | null>(null);
  const propertyTriggers = useRef(new Map<string, HTMLButtonElement>());
  const activeFieldIdentity = useRef(activeFieldId);
  activeFieldIdentity.current = activeFieldId;
  const navigation = useContext(TaskDetailNavigationContext);
  const richTextHandle = useRef<DatabaseRichTextCellHandle>(null);
  const [draftState, setDraftState] = useState({
    dirty: false,
    pending: false,
  });
  const registerEditor = navigation?.registerEditor;
  const activeDue = Boolean(
    activeFieldId &&
    managedTaskFields(record)?.get("task.dueDate")?.id === activeFieldId &&
    record.fields.some(
      (field) =>
        field.id === activeFieldId &&
        field.fieldType === DatabaseFieldKind.DateTime,
    ),
  );
  // A new opening owns a new token, including A→B→A field switches. Old Cell
  // cleanup callbacks cannot unregister a later editor for the same field ID.
  const dueEditorOwner = useMemo(
    () => ({}),
    [
      activeFieldId,
      editorIdentity,
      workspaceId,
      databaseId,
      row.row.id,
      canEdit,
      registerEditor,
    ],
  );
  const currentDueEditorOwner = useRef(dueEditorOwner);
  const dueEditorMounted = useRef(true);
  useEffect(() => {
    dueEditorMounted.current = true;
    return () => {
      dueEditorMounted.current = false;
    };
  }, []);
  currentDueEditorOwner.current = dueEditorOwner;
  const [dueEdit, setDueEdit] = useState<{
    owner: object;
    session: TaskDetailEditSession | null;
  }>();
  const onDueEditSessionChange = useCallback(
    (session: TaskDetailEditSession | null) => {
      if (
        !dueEditorMounted.current ||
        currentDueEditorOwner.current !== dueEditorOwner
      )
        return;
      setDueEdit({ owner: dueEditorOwner, session });
    },
    [dueEditorOwner],
  );
  const dueSession =
    activeDue && dueEdit?.owner === dueEditorOwner ? dueEdit.session : null;
  const activeRichText = record.fields.some(
    (field) =>
      field.id === activeFieldId &&
      field.fieldType === DatabaseFieldKind.RichText,
  );
  // A closed editor cannot keep the surrounding task locked after saving.
  const richTextPending = activeRichText && draftState.pending;
  const activeMemberPicker = record.fields.some(
    (field) =>
      field.id === activeFieldId &&
      (field.fieldType === DatabaseFieldKind.User ||
        field.fieldType === DatabaseFieldKind.Users),
  );
  const [editorIntent, setEditorIntent] = useState<TaskDetailEditorIntent>();
  const setDetailEditor = (kind: TaskDetailEditorIntent["kind"]) =>
    setEditorIntent((current) => ({
      kind,
      sequence: (current?.sequence ?? 0) + 1,
    }));
  const withEditorLeave = (next: () => void) => {
    if (navigation?.requestLeave) navigation.requestLeave(next);
    else next();
  };
  const ownsEditor = useRef(false);
  const [extraSections, setExtraSections] = useState<readonly string[]>([]);
  const revealSection = (section: string) =>
    openDatabaseDialogAfterMenuClose(() =>
      withEditorLeave(() => {
        setDetailEditor("close");
        setExtraSections((current) =>
          current.includes(section) ? current : [...current, section],
        );
      }),
    );
  const descriptor = presentation.descriptor;
  const projection = presentation.projection;
  const admitted = Boolean(
    descriptor &&
    projection?.databaseId === databaseId &&
    projection.rowId === row.row.id &&
    projection.managedSchema?.schemaRevision ===
      record.managedSchema?.schemaRevision,
  );
  const statusAction = useTaskStatusAction(
    async () => {
      await onChanged();
    },
    canEdit && admitted,
    {
      onOpenFormalReview: () =>
        setFocusDecisionToken((currentToken) => currentToken + 1),
    },
  );
  const statusPending = Boolean(statusAction.pending || statusAction.uncertain);
  const detailStatusUndoRef = useRef({
    undo: () =>
      withEditorLeave(() => {
        setDetailEditor("close");
        void statusAction.undoLast();
      }),
    dismissUndo: statusAction.dismissUndo,
    rowTitle: row.row.title,
    resolveStatusLabel: (statusId: string) => {
      const option = managedTaskFields(record)
        ?.get("task.status")
        ?.config.status?.options.find((item) => item.id === statusId);
      return tryTaskOptionDisplayName(
        t,
        "task.status",
        statusId,
        option?.name ?? statusId,
      );
    },
  });
  detailStatusUndoRef.current = {
    undo: () =>
      withEditorLeave(() => {
        setDetailEditor("close");
        void statusAction.undoLast();
      }),
    dismissUndo: statusAction.dismissUndo,
    rowTitle: row.row.title,
    resolveStatusLabel: (statusId: string) => {
      const option = managedTaskFields(record)
        ?.get("task.status")
        ?.config.status?.options.find((item) => item.id === statusId);
      return tryTaskOptionDisplayName(
        t,
        "task.status",
        statusId,
        option?.name ?? statusId,
      );
    },
  };
  useEffect(() => {
    const undo = statusAction.undo;
    if (!undo) return;
    let active = true;
    const toastId = `task-detail-status-undo:${undo.rowId}`;
    notify.success(
      {
        title: detailStatusUndoRef.current.rowTitle || t.Status(),
        message: `${t.Status()}: ${detailStatusUndoRef.current.resolveStatusLabel(undo.appliedValue)}`,
        actions: [
          {
            key: "task-detail-status-undo",
            label: t.Undo(),
            onClick: () => detailStatusUndoRef.current.undo(),
          },
        ],
        onDismiss: () => {
          if (active) detailStatusUndoRef.current.dismissUndo();
        },
      },
      { id: toastId, duration: 6000 },
    );
    return () => {
      active = false;
      notify.dismiss(toastId);
    };
  }, [statusAction.undo, t]);
  useEffect(() => {
    // Deferred editors and the native due popover own their initial input focus.
    if (
      !activeFieldId ||
      !admitted ||
      activeRichText ||
      activeMemberPicker ||
      activeDue
    )
      return;
    const root = fieldEditorRef.current;
    // Native date pickers also mount a hidden submission input.
    const control =
      root?.querySelector<HTMLElement>(
        'input:not(:disabled):not([type="hidden"]), textarea:not(:disabled), [contenteditable="true"], [role="slider"], [role="combobox"]',
      ) ?? root?.querySelector<HTMLElement>("button:not(:disabled)");
    control?.focus();
  }, [activeFieldId, admitted, activeRichText, activeMemberPicker, activeDue]);
  useEffect(() => {
    // The single navigation guard belongs to the active editor. An idle detail
    // must not unregister a subtask draft owned by its mounted child editor.
    if ((canEdit && (activeRichText || statusPending)) || dueSession) {
      ownsEditor.current = true;
      registerEditor?.({
        dirty: Boolean(
          (activeRichText && draftState.dirty) || dueSession?.dirty,
        ),
        pending:
          statusPending || richTextPending || Boolean(dueSession?.pending),
        apply: () =>
          dueSession
            ? dueSession.apply()
            : (richTextHandle.current?.saveDraft() ?? Promise.resolve(false)),
        discard: () =>
          dueSession
            ? dueSession.discard()
            : richTextHandle.current?.discardDraft(),
      });
    } else if (ownsEditor.current) {
      ownsEditor.current = false;
      registerEditor?.(null);
    }
  }, [
    registerEditor,
    canEdit,
    activeRichText,
    draftState.dirty,
    richTextPending,
    statusPending,
    dueSession,
  ]);
  useEffect(
    () => () => {
      if (ownsEditor.current) {
        ownsEditor.current = false;
        registerEditor?.(null);
      }
    },
    [registerEditor, activeFieldId],
  );
  const consumedFocusDue = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (!focusDue || !admitted || consumedFocusDue.current === focusDue) return;
    const fieldId = managedTaskFields(record)?.get("task.dueDate")?.id;
    if (!fieldId) return;
    // Consume before asking to leave: Stay cancels this intent, and a later
    // record refresh must not reopen or replace an edited property.
    consumedFocusDue.current = focusDue;
    if (activeFieldIdentity.current === fieldId) {
      if (!dueSession?.pending && !statusPending)
        setDueOpenRequest((request) => request + 1);
      return;
    }
    const open = () => {
      setEditorIntent((current) => ({
        kind: "close",
        sequence: (current?.sequence ?? 0) + 1,
      }));
      setActiveFieldId(fieldId);
      setDueOpenRequest((request) => request + 1);
    };
    if (navigation?.requestLeave) navigation.requestLeave(open);
    else open();
  }, [
    focusDue,
    admitted,
    record,
    navigation?.requestLeave,
    dueSession?.pending,
    statusPending,
  ]);
  useEffect(() => {
    // Native data may arrive before the file-authored editors. A navigation
    // focus request must wait for the admitted presentation's DOM commit.
    if (admitted) onPresentationReady?.();
  }, [admitted, descriptor, activeFieldId, onPresentationReady]);
  const backAction = navigation?.back ? (
    <Button type="button" variant="secondary" onClick={navigation.back}>
      {t["com.myoxus.backButton"]()}
    </Button>
  ) : null;
  if (!descriptor || !projection || !admitted) {
    return (
      <DatabaseReminderPresentation.Provider value={null}>
        <Stack data-testid="database-row-detail-content">
          <DatabaseRowStateBadges row={row} />
          <Group align="flex-start" justify="space-between" wrap="nowrap">
            {backAction}
            {includeTitle ? (
              <MyoxusText component="div" typographySlot="h2">
                {row.row.title}
              </MyoxusText>
            ) : null}
            {headerActions}
          </Group>
          <Group>{row.row.deletedAt ? restoreAction : null}</Group>
          {presentation.isLoading ? (
            <Loading />
          ) : (
            <Notice tone="warning">
              <Button
                onClick={() => {
                  void onChanged();
                  void presentation.mutate();
                }}
              >
                {t.Retry()}
              </Button>
            </Notice>
          )}
        </Stack>
      </DatabaseReminderPresentation.Provider>
    );
  }
  const groups = descriptor.presentation.steps.flatMap((step) => step.groups);
  const reminder =
    groups
      .flatMap((group) => group.controls)
      .find((control) => control.kind === AssistantControlKind.Reminder) ??
    null;
  const roles = new Map(
    record.fieldRoles
      .filter(
        (role) =>
          role.rowKindScope === row.row.rowKind &&
          projection.fields.some(
            (field) =>
              field.fieldId === role.fieldId &&
              field.binding.roleKey === role.roleKey,
          ),
      )
      .map((role) => [role.fieldId, role]),
  );
  const matchingCatalog =
    catalog.descriptor?.identity.digest === descriptor.identity.digest &&
    catalog.descriptor.identity.id === descriptor.identity.id &&
    catalog.descriptor.identity.version === descriptor.identity.version
      ? catalog.descriptor
      : null;
  const declared =
    matchingCatalog?.presentation.steps.flatMap((step) =>
      step.groups.flatMap((group) => group.controls),
    ) ?? [];
  // The server admits bindings independently of presence-filtered controls.
  // Empty stored fields must remain available to the deliberate Add action.
  const fields = projection.fields.flatMap((resolved) => {
    const field = record.fields.find((field) => field.id === resolved.fieldId);
    return field ? [field] : [];
  });
  const taskFields = managedTaskFields(record);
  const titleField = taskFields?.get("task.title");
  const statusField = taskFields?.get("task.status");
  const dueField = taskFields?.get("task.dueDate");
  const statusValue = statusField
    ? (getCellPrimitiveValue(row, statusField) ??
      statusField.config.status?.defaultOptionId)
    : null;
  const status = statusField?.config.status?.options.find(
    (option) => option.id === statusValue,
  );
  const statusKnown = Boolean(status);
  const bindingRoles = new Map(
    [...(taskFields ?? [])].map(([role, field]) => [field.id, role]),
  );
  const roleKey = (field: DatabaseField) => bindingRoles.get(field.id);
  const fieldLabel = (field: DatabaseField) =>
    databaseFieldDisplayName(t, record, row, field);
  const attribution = (field: DatabaseField) =>
    ["task.assignedBy", "task.completedAt", "task.completedBy"].includes(
      roleKey(field) ?? "",
    ) ||
    [
      DatabaseFieldKind.CreatedBy,
      DatabaseFieldKind.CreatedTime,
      DatabaseFieldKind.UpdatedBy,
      DatabaseFieldKind.UpdatedTime,
      DatabaseFieldKind.UniqueId,
    ].includes(field.fieldType);
  const editableFields = fields.filter(
    (field) =>
      !attribution(field) &&
      ![
        "task.title",
        "task.status",
        "task.dueDate",
        "task.parent",
        "task.blockedBy",
      ].includes(roleKey(field) ?? ""),
  );
  const primaryRoles = ["task.description", "task.assignees"];
  const missingFields = [
    ...primaryRoles.flatMap((role) =>
      editableFields.filter((field) => roleKey(field) === role),
    ),
    ...editableFields.filter(
      (field) => !primaryRoles.includes(roleKey(field) ?? ""),
    ),
  ].filter((field) => !hasMeaningfulTaskValue(row, field));
  const openField = (field: DatabaseField, trigger?: HTMLElement) => {
    propertyTrigger.current = trigger ?? addPropertyRef.current;
    openDatabaseDialogAfterMenuClose(() =>
      withEditorLeave(() => {
        setDetailEditor("close");
        setActiveFieldId(field.id);
        if (managedTaskFields(record)?.get("task.dueDate")?.id === field.id)
          setDueOpenRequest((request) => request + 1);
      }),
    );
  };
  const closeField = () => {
    const fieldId = activeFieldId;
    setActiveFieldId(null);
    requestAnimationFrame(() => {
      // Editing replaces the value trigger. Restore its new instance, unless
      // the leave guard has already admitted another field editor.
      if (activeFieldIdentity.current !== null) return;
      const trigger =
        (fieldId && propertyTriggers.current.get(fieldId)) ||
        propertyTrigger.current;
      (trigger?.isConnected ? trigger : addPropertyRef.current)?.focus();
    });
  };
  const requestDetailEditor = (kind: TaskDetailEditorIntent["kind"]) =>
    withEditorLeave(() => {
      setActiveFieldId(null);
      setDetailEditor(kind);
    });
  const openRelation = (kind: TaskDetailEditorIntent["kind"]) =>
    openDatabaseDialogAfterMenuClose(() => requestDetailEditor(kind));
  const editorChanged: DatabaseChangeHandler = async (reason) => {
    await onChanged(reason);
    closeField();
  };
  const descriptionField = fields.find(
    (field) => roleKey(field) === "task.description",
  );
  const secondaryFields = fields.filter(
    (field) =>
      ![
        "task.title",
        "task.status",
        "task.description",
        "task.dueDate",
        "task.assignees",
        "task.parent",
        "task.blockedBy",
      ].includes(roleKey(field) ?? "") &&
      (field.id === activeFieldId || hasMeaningfulTaskValue(row, field)),
  );
  const informationFields = secondaryFields.filter(attribution);
  const propertyFields = secondaryFields.filter((field) => !attribution(field));
  const hasSource = groups.some((group) =>
    group.controls.some(
      (control) => control.kind === AssistantControlKind.SourceOrigin,
    ),
  );
  const canParent =
    canEdit &&
    taskFields?.get("task.parent") &&
    declared.some((control) => control.kind === AssistantControlKind.Parent);
  const canBlock =
    canEdit &&
    taskFields?.get("task.blockedBy") &&
    declared.some((control) => control.kind === AssistantControlKind.BlockedBy);
  const relationships =
    canParent || canBlock ? (
      <>
        {canParent ? (
          <>
            {canCreate ? (
              <MenuItem
                prefixIcon={<PlusIcon />}
                disabled={Boolean(activeFieldId)}
                onSelect={() => openRelation("create")}
              >
                {t["com.myoxus.database.task-children.add"]()}
              </MenuItem>
            ) : null}
            <MenuItem
              prefixIcon={<GitBranchIcon />}
              disabled={Boolean(activeFieldId)}
              onSelect={() => openRelation("parent")}
            >
              {t["com.myoxus.database.task-parent.label"]()}
            </MenuItem>
          </>
        ) : null}
        {canBlock ? (
          <MenuItem
            prefixIcon={<BanIcon />}
            disabled={Boolean(activeFieldId)}
            onSelect={() => openRelation("blockedBy")}
          >
            {t["com.myoxus.database.task-blocking.blocked-by"]()}
          </MenuItem>
        ) : null}
      </>
    ) : null;
  const documents = declared.some(
    (control) => control.kind === AssistantControlKind.RowContent,
  ) ? (
    <MenuItem
      prefixIcon={<DocsIcon />}
      disabled={Boolean(activeFieldId)}
      onSelect={() => revealSection("content")}
    >
      {t["com.myoxus.database.row_content.title"]()}
    </MenuItem>
  ) : null;
  const renderFieldEditor = (field: DatabaseField) => (
    <Stack ref={fieldEditorRef} data-testid="task-property-editor">
      <DatabaseViewFieldValues
        autoFocus
        databaseId={databaseId}
        fields={[field]}
        onChanged={editorChanged}
        record={record}
        row={row}
        rows={rows}
        readonly={!canEdit || attribution(field)}
        expandedEditors
        richTextHandleRef={richTextHandle}
        onRichTextDraftStateChange={setDraftState}
        onEditSessionChange={activeDue ? onDueEditSessionChange : undefined}
        dueOpenRequest={activeDue ? dueOpenRequest : undefined}
        onDueCancel={
          activeDue
            ? () => {
                if (
                  dueEditorMounted.current &&
                  currentDueEditorOwner.current === dueEditorOwner &&
                  activeFieldIdentity.current === field.id
                )
                  closeField();
              }
            : undefined
        }
        onInlineEditChange={(editing) => {
          if (!editing && field.fieldType === DatabaseFieldKind.RichText)
            closeField();
        }}
        roleByFieldId={roles}
        beforeCommitField={
          reviewLookupExpected
            ? async (targetField) => {
                if (roleKey(targetField) !== "task.assignees") return true;
                if (assigneeGuardOpenRef.current) return false;
                const capturedIdentity = identityRef.current;
                const capturedRowId = rowIdRef.current;
                const guardTarget = await resolveActiveReviewGuardTarget();
                if (guardTarget === null) return false;
                if (!guardTarget) return true;
                assigneeGuardOpenRef.current = true;
                const handle = openDocumentReviewMutationGuard({
                  openConfirmModal,
                  closeConfirmModal,
                  t,
                });
                assigneeGuardCancelRef.current = handle.cancel;
                let choice: "formal" | "proceed" | "cancel" = "cancel";
                try {
                  choice = await handle.promise;
                } finally {
                  if (assigneeGuardCancelRef.current === handle.cancel) {
                    assigneeGuardCancelRef.current = null;
                  }
                  assigneeGuardOpenRef.current = false;
                }
                if (
                  !aliveRef.current ||
                  identityRef.current !== capturedIdentity ||
                  rowIdRef.current !== capturedRowId ||
                  !canEditRef.current
                ) {
                  return false;
                }
                if (choice === "formal") {
                  closeField();
                  setFocusDecisionToken((currentToken) => currentToken + 1);
                  return false;
                }
                return choice === "proceed";
              }
            : undefined
        }
      />
      {field.fieldType !== DatabaseFieldKind.RichText ? (
        <Button variant="secondary" onClick={() => withEditorLeave(closeField)}>
          {t["com.myoxus.peek-view-controls.close"]()}
        </Button>
      ) : null}
    </Stack>
  );
  const renderFieldValue = (field: DatabaseField, valueOnly = false) => {
    if (!valueOnly && activeFieldId === field.id)
      return renderFieldEditor(field);
    const value = (
      <DatabaseViewFieldValues
        databaseId={databaseId}
        fields={[field]}
        onChanged={onChanged}
        record={record}
        row={row}
        rows={rows}
        readonly
        valuesOnly
        roleByFieldId={roles}
      />
    );
    return canEdit && !attribution(field) ? (
      <InlineContentTrigger
        ref={(node) => {
          if (node) propertyTriggers.current.set(field.id, node);
          else propertyTriggers.current.delete(field.id);
        }}
        aria-label={fieldLabel(field)}
        disabled={
          statusPending ||
          richTextPending ||
          (valueOnly && activeFieldId === field.id)
        }
        onClick={(event) => openField(field, event.currentTarget)}
      >
        {value}
      </InlineContentTrigger>
    ) : (
      value
    );
  };
  const statusOptions = statusField?.config.status?.options ?? [];
  const optimisticStatus = (() => {
    const target = statusAction.pending ? statusAction.optimisticTarget : null;
    if (
      !target ||
      target.databaseId !== databaseId ||
      target.rowId !== row.row.id
    ) {
      return status;
    }
    if (typeof target.selection === "string") {
      return (
        statusOptions.find((option) => option.id === target.selection) ?? status
      );
    }
    const targetGroup = target.selection
      ? DatabaseStatusGroup.Complete
      : DatabaseStatusGroup.NotStarted;
    const matches = statusOptions.filter(
      (option) => option.group === targetGroup,
    );
    return matches.length === 1 ? matches[0] : status;
  })();
  const isComplete =
    effectiveStatusGroup(optimisticStatus) === DatabaseStatusGroup.Complete;
  const toggleGroup = isComplete
    ? DatabaseStatusGroup.NotStarted
    : DatabaseStatusGroup.Complete;
  const canToggleComplete = Boolean(
    statusField &&
    statusKnown &&
    statusOptions.filter((option) => option.group === toggleGroup).length === 1,
  );
  const assigneesField = fields.find(
    (field) => roleKey(field) === "task.assignees",
  );
  const showAssigneesRow = Boolean(
    assigneesField &&
    (assigneesField.id === activeFieldId ||
      hasMeaningfulTaskValue(row, assigneesField)),
  );
  const hasDueValue = Boolean(
    dueField && hasMeaningfulTaskValue(row, dueField),
  );
  const renderDataListRows = (listFields: DatabaseField[]) => (
    <DataList
      orientation="horizontal"
      size="sm"
      labelWidth={0}
      styles={TASK_DETAIL_DATA_LIST_STYLES}
    >
      {listFields.map((field) => (
        <DataList.Item key={field.id}>
          <DataList.ItemLabel>{fieldLabel(field)}</DataList.ItemLabel>
          <DataList.ItemValue>
            <Box w="100%" miw={0}>
              {renderFieldValue(field)}
            </Box>
          </DataList.ItemValue>
        </DataList.Item>
      ))}
    </DataList>
  );
  const groupedMissingFields = (() => {
    const groupsMap: Record<
      "planning" | "classification" | "content-references",
      DatabaseField[]
    > = {
      planning: [],
      classification: [],
      "content-references": [],
    };
    for (const field of missingFields) {
      groupsMap[classifyTaskAddFieldGroup(field, roleKey(field))].push(field);
    }
    return (
      [
        {
          key: "planning" as const,
          label: t["com.myoxus.database.tasks.field-group.planning"](),
          fields: groupsMap.planning,
        },
        {
          key: "classification" as const,
          label: t["com.myoxus.database.tasks.field-group.classification"](),
          fields: groupsMap.classification,
        },
        {
          key: "content-references" as const,
          label:
            t["com.myoxus.database.tasks.field-group.content-references"](),
          fields: groupsMap["content-references"],
        },
      ] as const
    ).filter((group) => group.fields.length > 0);
  })();
  const descriptionValue = descriptionField
    ? (getCellPrimitiveValue(row, descriptionField) as DatabaseRichTextValue)
    : null;
  const descriptionContent =
    descriptionField && descriptionValue?.document ? (
      <RichTextInput
        aria-label={fieldLabel(descriptionField)}
        readOnly
        unstyled
        value={descriptionValue.document}
        onChange={() => {}}
      />
    ) : descriptionField ? (
      <DatabaseViewFieldValues
        databaseId={databaseId}
        fields={[descriptionField]}
        onChanged={onChanged}
        record={record}
        row={row}
        rows={rows}
        readonly
        valuesOnly
        roleByFieldId={roles}
      />
    ) : null;
  return (
    <DatabaseReminderPresentation.Provider value={reminder}>
      <Stack gap="md" data-testid="database-row-detail-content">
        <DatabaseRowStateBadges row={row} />
        <Group
          align="flex-start"
          justify="space-between"
          gap="xs"
          wrap="nowrap"
        >
          <Group
            align="flex-start"
            gap="xs"
            wrap="nowrap"
            flex="1 1 auto"
            miw={0}
          >
            {backAction}
            {includeTitle && statusField && statusKnown ? (
              <Box pt="2xs" flex="0 0 auto">
                <Checkbox
                  checked={isComplete}
                  disabled={
                    !canEdit ||
                    !statusAction.canEdit ||
                    !canToggleComplete ||
                    statusPending ||
                    richTextPending
                  }
                  aria-label={`${
                    isComplete
                      ? t["com.myoxus.database.tasks.reopen"]()
                      : t["com.myoxus.database.tasks.mark-complete"]()
                  }: ${row.row.title}`}
                  data-testid="task-detail-complete-checkbox"
                  onChange={() =>
                    withEditorLeave(() => {
                      setActiveFieldId(null);
                      setDetailEditor("close");
                      void (async () => {
                        const guardTarget =
                          await resolveActiveReviewGuardTarget();
                        if (guardTarget === null) return;
                        await statusAction.change(
                          { databaseId, rowId: row.row.id, ...guardTarget },
                          !isComplete,
                        );
                      })();
                    })
                  }
                />
              </Box>
            ) : null}
            {includeTitle && titleField ? (
              <Box flex="1 1 auto" miw={0}>
                <MyoxusText component="div" typographySlot="h2">
                  {canEdit ? (
                    <DatabaseRowTitle
                      databaseId={databaseId}
                      onChanged={onChanged}
                      record={record}
                      row={row}
                      rows={rows}
                      titleField={titleField}
                      viewId={viewId}
                      displayLineClamp={false}
                      onRequestInlineEdit={(start) =>
                        withEditorLeave(() => {
                          setActiveFieldId(null);
                          setDetailEditor("close");
                          start();
                        })
                      }
                    />
                  ) : (
                    row.row.title
                  )}
                </MyoxusText>
              </Box>
            ) : null}
          </Group>
          <TaskDetailCommands.Provider value={{ relationships, documents }}>
            {headerActions}
          </TaskDetailCommands.Provider>
        </Group>
        {row.row.deletedAt ? restoreAction : null}
        {reviewLookupExpected ? (
          <DocumentReviewTaskCard
            databaseId={databaseId}
            rowId={row.row.id}
            revision={revision}
            onChanged={onChanged}
            onReviewLoaded={handleReviewLoaded}
            onOpenDoc={contentController.onOpenDoc}
            onOpenTask={onOpenTask}
            focusDecisionRequest={focusDecisionToken || undefined}
            onDecisionFocused={() => {
              if (pendingExternalFocusRef.current != null) {
                const ack = pendingExternalFocusRef.current;
                pendingExternalFocusRef.current = null;
                onReviewFocused?.(ack);
              }
            }}
          />
        ) : null}
        {descriptionField &&
        (descriptionField.id === activeFieldId ||
          hasMeaningfulTaskValue(row, descriptionField)) ? (
          <Stack gap="2xs">
            <MyoxusText tone="secondary" typographySlot="body-small">
              {fieldLabel(descriptionField)}
            </MyoxusText>
            {descriptionField.id === activeFieldId ? (
              renderFieldEditor(descriptionField)
            ) : canEdit ? (
              <InlineContentTrigger
                ref={(node) => {
                  if (node)
                    propertyTriggers.current.set(descriptionField.id, node);
                  else propertyTriggers.current.delete(descriptionField.id);
                }}
                aria-label={fieldLabel(descriptionField)}
                disabled={statusPending || richTextPending}
                onClick={(event) =>
                  openField(descriptionField, event.currentTarget)
                }
              >
                {descriptionContent}
              </InlineContentTrigger>
            ) : (
              descriptionContent
            )}
          </Stack>
        ) : null}
        <Stack gap="sm" data-testid="database-row-detail-fields">
          {statusField ||
          showAssigneesRow ||
          dueField ||
          propertyFields.length ? (
            <DataList
              orientation="horizontal"
              size="sm"
              labelWidth={0}
              styles={TASK_DETAIL_DATA_LIST_STYLES}
              data-testid="task-detail-properties"
            >
              {statusField ? (
                <DataList.Item>
                  <DataList.ItemLabel>
                    {fieldLabel(statusField)}
                  </DataList.ItemLabel>
                  <DataList.ItemValue>
                    <FormSelect
                      aria-label={fieldLabel(statusField)}
                      value={optimisticStatus?.id ?? null}
                      placeholder={t["com.myoxus.database.conflict.unknown"]()}
                      data={statusOptions.map((option) => ({
                        value: option.id,
                        label: tryTaskOptionDisplayName(
                          t,
                          "task.status",
                          option.id,
                          option.name,
                        ),
                      }))}
                      disabled={
                        !canEdit ||
                        !statusAction.canEdit ||
                        !statusKnown ||
                        statusPending ||
                        richTextPending
                      }
                      onChange={(value) =>
                        withEditorLeave(() => {
                          setActiveFieldId(null);
                          setDetailEditor("close");
                          const targetStatusGroup =
                            statusOptions.find((option) => option.id === value)
                              ?.group ?? null;
                          void (async () => {
                            const guardTarget =
                              await resolveActiveReviewGuardTarget();
                            if (guardTarget === null) return;
                            await statusAction.change(
                              {
                                databaseId,
                                rowId: row.row.id,
                                ...guardTarget,
                                targetStatusGroup,
                              },
                              value,
                            );
                          })();
                        })
                      }
                    />
                  </DataList.ItemValue>
                </DataList.Item>
              ) : null}
              {showAssigneesRow && assigneesField ? (
                <DataList.Item>
                  <DataList.ItemLabel>
                    {fieldLabel(assigneesField)}
                  </DataList.ItemLabel>
                  <DataList.ItemValue>
                    <Box w="100%" miw={0}>
                      {renderFieldValue(assigneesField)}
                    </Box>
                  </DataList.ItemValue>
                </DataList.Item>
              ) : null}
              {dueField ? (
                <DataList.Item>
                  <DataList.ItemLabel>
                    {fieldLabel(dueField)}
                  </DataList.ItemLabel>
                  <DataList.ItemValue>
                    <Stack gap="xs" w="100%" miw={0}>
                      {dueField.id === activeFieldId
                        ? renderFieldEditor(dueField)
                        : null}
                      <Group gap="xs" wrap="wrap" align="center">
                        {dueField.id !== activeFieldId ? (
                          <>
                            {canEdit ? (
                              <Button
                                ref={(node) => {
                                  if (node)
                                    propertyTriggers.current.set(
                                      dueField.id,
                                      node,
                                    );
                                  else
                                    propertyTriggers.current.delete(
                                      dueField.id,
                                    );
                                }}
                                variant="secondary"
                                size="sm"
                                prefix={<CalendarDaysIcon aria-hidden="true" />}
                                disabled={statusPending || richTextPending}
                                aria-label={
                                  hasDueValue
                                    ? `${fieldLabel(dueField)}: ${formatCellValue(row, dueField, t.language, { checkboxTrue: t["com.myoxus.database.cell.checked"]() }, regionalPreferences)}`
                                    : fieldLabel(dueField)
                                }
                                data-testid="task-detail-due-trigger"
                                onClick={(event) =>
                                  openField(dueField, event.currentTarget)
                                }
                              >
                                {hasDueValue
                                  ? formatCellValue(
                                      row,
                                      dueField,
                                      t.language,
                                      {
                                        checkboxTrue:
                                          t[
                                            "com.myoxus.database.cell.checked"
                                          ](),
                                      },
                                      regionalPreferences,
                                    )
                                  : t[
                                      "com.myoxus.database.tasks.choose-date"
                                    ]()}
                              </Button>
                            ) : (
                              renderFieldValue(dueField, true)
                            )}
                            {hasDueValue ? (
                              <DatabaseReminderControl
                                field={dueField}
                                record={record}
                                row={row}
                              />
                            ) : null}
                          </>
                        ) : null}
                        {/* Keep this owner mounted when adoption fills an absent Due,
                            so native Modal focus returns to the same stable trigger. */}
                        <TaskRecurrenceControl
                          record={record}
                          row={row}
                          onOpenTask={onOpenTask}
                          onRequestOpen={(open) =>
                            withEditorLeave(() => {
                              setActiveFieldId(null);
                              setDetailEditor("close");
                              open();
                            })
                          }
                          onEditOccurrence={
                            canEdit
                              ? () =>
                                  openField(
                                    dueField,
                                    propertyTriggers.current.get(dueField.id),
                                  )
                              : undefined
                          }
                          canConfigure={
                            canEdit &&
                            statusKnown &&
                            status?.group !== DatabaseStatusGroup.Complete &&
                            status?.group !== DatabaseStatusGroup.Archived
                          }
                          onChanged={onChanged}
                        />
                      </Group>
                    </Stack>
                  </DataList.ItemValue>
                </DataList.Item>
              ) : null}
              {propertyFields.map((field) => (
                <DataList.Item key={field.id}>
                  <DataList.ItemLabel>{fieldLabel(field)}</DataList.ItemLabel>
                  <DataList.ItemValue>
                    <Box w="100%" miw={0}>
                      {renderFieldValue(field)}
                    </Box>
                  </DataList.ItemValue>
                </DataList.Item>
              ))}
            </DataList>
          ) : null}
          {canEdit && groupedMissingFields.length ? (
            <Group justify="flex-start">
              <Menu
                items={
                  <MenuPanel data-testid="task-detail-add-field-menu">
                    {groupedMissingFields.map((group, groupIndex) => (
                      <Fragment key={group.key}>
                        {groupIndex > 0 ? <MenuSeparator /> : null}
                        <MenuSectionLabel>{group.label}</MenuSectionLabel>
                        {group.fields.map((field) => (
                          <MenuItem
                            key={field.id}
                            prefixIcon={taskAddFieldIcon(field, roleKey(field))}
                            onSelect={() => openField(field)}
                          >
                            {fieldLabel(field)}
                          </MenuItem>
                        ))}
                      </Fragment>
                    ))}
                  </MenuPanel>
                }
              >
                <Button
                  ref={addPropertyRef}
                  variant="secondary"
                  size="sm"
                  prefix={<PlusIcon />}
                  data-testid="task-detail-add-field"
                  disabled={
                    !matchingCatalog || statusPending || richTextPending
                  }
                >
                  {t["com.myoxus.database.field.add"]()}
                </Button>
              </Menu>
            </Group>
          ) : null}
        </Stack>
        {statusAction.failed || statusAction.uncertain ? (
          <Notice
            tone="warning"
            title={
              statusAction.uncertain
                ? statusAction.refreshFailed
                  ? t["com.myoxus.database.tasks.status-refresh-failed"]()
                  : t["com.myoxus.database.tasks.status-unconfirmed"]()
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
        {informationFields.length || hasSource ? (
          <Accordion data-testid="task-information">
            <AccordionItem value="information">
              <AccordionControl>
                {t["com.myoxus.common.task-information"]()}
              </AccordionControl>
              <AccordionPanel>
                <Stack gap="sm">
                  {informationFields.length
                    ? renderDataListRows(informationFields)
                    : null}
                  {hasSource ? (
                    <DatabaseRowSource
                      workspaceId={workspaceId}
                      databaseId={databaseId}
                      rowId={row.row.id}
                      onOpenDoc={contentController.onOpenDoc}
                    />
                  ) : null}
                </Stack>
              </AccordionPanel>
            </AccordionItem>
          </Accordion>
        ) : null}
        <AssistantGroups
          grouped={false}
          descriptor={descriptor}
          stepId={descriptor.presentation.steps[0]?.id}
          artworkServer={presentation.owner.server}
          groups={groups}
          answers={{}}
          disabled={!canEdit}
          renderGroup={(group, children) => {
            if (!group.controls.length) return null;
            if (group.role === AssistantGroupRole.More) return null;
            return children;
          }}
          adapters={{
            control: (control) => {
              switch (control.kind) {
                case AssistantControlKind.NativeCell:
                  // Values belong to their direct property or information row.
                  return null;
                case AssistantControlKind.SourceOrigin:
                  // Provenance is available on demand with the Task identity.
                  return null;
                case AssistantControlKind.Parent:
                  return (
                    <DatabaseTaskRelationsSection
                      hideEmpty
                      editorIntent={editorIntent}
                      onEditRequest={requestDetailEditor}
                      canEdit={canEdit}
                      onChanged={onChanged}
                      record={record}
                      row={row}
                      rows={rows}
                    />
                  );
                case AssistantControlKind.BlockedBy:
                  return (
                    <DatabaseTaskBlockingSection
                      hideEmpty
                      editorIntent={editorIntent}
                      onEditRequest={requestDetailEditor}
                      canEdit={canEdit}
                      onChanged={onChanged}
                      record={record}
                      row={row}
                      rows={rows}
                    />
                  );
                case AssistantControlKind.Reminder:
                  // The existing DateTime cell owns the personal reminder popover.
                  return null;
                case AssistantControlKind.RowContent:
                  if (!extraSections.includes("content"))
                    return row.row.contentDocument ? (
                      <DatabaseRowContent
                        controller={contentController}
                        compact
                      />
                    ) : null;
                  return (
                    <Accordion
                      defaultValue="page-content"
                      data-testid="database-row-page-content-section"
                    >
                      <AccordionItem value="page-content">
                        <AccordionControl>
                          {t["com.myoxus.database.row_content.title"]()}
                        </AccordionControl>
                        <AccordionPanel>
                          <DatabaseRowContent
                            controller={contentController}
                            showOpenCommand
                          />
                        </AccordionPanel>
                      </AccordionItem>
                    </Accordion>
                  );
                case AssistantControlKind.Activity:
                  return (
                    <Accordion
                      value={activityOpen ? "activity" : null}
                      onChange={(value) =>
                        onActivityOpenChange(value === "activity")
                      }
                      data-testid="database-row-activity-section"
                    >
                      <AccordionItem value="activity">
                        <AccordionControl>
                          {t["com.myoxus.database.row_menu.view-activity"]()}
                        </AccordionControl>
                        <AccordionPanel>
                          <DatabaseRowActivityPanel
                            active={activityOpen}
                            taskDatabaseId={databaseId}
                            rowId={row.row.id}
                            workspaceId={workspaceId}
                          />
                        </AccordionPanel>
                      </AccordionItem>
                    </Accordion>
                  );
                case AssistantControlKind.Follow:
                case AssistantControlKind.RowLifecycle:
                  // Native commands remain in the Row action menu.
                  return null;
                default:
                  return undefined;
              }
            },
          }}
        />
      </Stack>
    </DatabaseReminderPresentation.Provider>
  );
}

function GenericDatabaseRowDetailBody({
  activityOpen,
  canEdit,
  contentController,
  databaseId,
  includeTitle,
  onActivityOpenChange,
  onChanged,
  record,
  row,
  rows,
  viewId,
  workspaceId,
}: DatabaseRowDetailBodyProps) {
  const t = useI18n();
  const layout = resolveDatabaseRowFieldLayout(record, row);
  const { titleField } = layout;
  const morePropertyCount = layout.moreFields.length;

  return (
    <Stack gap="md" data-testid="database-row-detail-content">
      {row.redacted || row.row.deletedAt ? (
        <DatabaseRowStateBadges row={row} />
      ) : null}
      {includeTitle ? (
        <MyoxusText component="div" typographySlot="card-title">
          {canEdit ? (
            <DatabaseRowTitle
              databaseId={databaseId}
              displayLineClamp={2}
              onChanged={onChanged}
              record={record}
              row={row}
              rows={rows}
              titleField={titleField}
              viewId={viewId}
            />
          ) : (
            row.row.title
          )}
        </MyoxusText>
      ) : null}
      {row.row.rowKind === "task" ? (
        <DatabaseRowSource
          workspaceId={workspaceId}
          databaseId={databaseId}
          rowId={row.row.id}
          onOpenDoc={contentController.onOpenDoc}
        />
      ) : null}
      {record.database.profileKind === DatabaseProfileKind.Project &&
      row.row.rowKind === "task" &&
      !layout.descriptionField ? (
        <FormRow label={t["com.myoxus.common.description"]()}>
          <MyoxusText tone="secondary">
            {t["com.myoxus.database.cell.empty"]()}
          </MyoxusText>
        </FormRow>
      ) : null}
      {layout.descriptionField ? (
        <DatabaseViewFieldValues
          databaseId={databaseId}
          fields={[layout.descriptionField]}
          onChanged={onChanged}
          record={record}
          row={row}
          rows={rows}
          showLabels
          readonly={!canEdit}
          roleByFieldId={layout.roleByFieldId}
        />
      ) : null}
      {layout.workflowFields.length ? (
        <Stack gap="xs" data-testid="database-row-workflow-fields">
          <MyoxusText tone="secondary" typographySlot="body-small">
            {t["com.myoxus.document-metadata.section.workflow"]()}
          </MyoxusText>
          <DatabaseViewFieldValues
            databaseId={databaseId}
            fields={layout.workflowFields}
            onChanged={onChanged}
            record={record}
            row={row}
            rows={rows}
            showLabels
            readonly={!canEdit}
            expandedEditors
            roleByFieldId={layout.roleByFieldId}
          />
        </Stack>
      ) : null}
      <DatabaseTaskRelationsSection
        canEdit={canEdit}
        onChanged={onChanged}
        record={record}
        row={row}
        rows={rows}
      />
      <DatabaseTaskBlockingSection
        canEdit={canEdit}
        onChanged={onChanged}
        record={record}
        row={row}
        rows={rows}
      />
      {layout.detailFields.length ? (
        <Accordion data-testid="database-row-detail-fields">
          <AccordionItem value="details">
            <AccordionControl>
              {t["com.myoxus.database.create.assistant.step.details"]()}
            </AccordionControl>
            <AccordionPanel>
              <DatabaseViewFieldValues
                databaseId={databaseId}
                fields={layout.detailFields}
                onChanged={onChanged}
                record={record}
                row={row}
                rows={rows}
                showLabels
                readonly={!canEdit}
                expandedEditors
                roleByFieldId={layout.roleByFieldId}
              />
            </AccordionPanel>
          </AccordionItem>
        </Accordion>
      ) : null}
      {morePropertyCount ? (
        <Accordion data-testid="database-row-empty-properties">
          <AccordionItem value="empty-properties">
            <AccordionControl>
              {morePropertyCount === 1
                ? t["com.myoxus.page-properties.more-property.one"]({
                    count: "1",
                  })
                : t["com.myoxus.page-properties.more-property.more"]({
                    count: String(morePropertyCount),
                  })}
            </AccordionControl>
            <AccordionPanel>
              <DatabaseViewFieldValues
                databaseId={databaseId}
                fields={layout.moreFields}
                onChanged={onChanged}
                record={record}
                row={row}
                rows={rows}
                showLabels
                readonly={!canEdit}
                expandedEditors
                roleByFieldId={layout.roleByFieldId}
              />
            </AccordionPanel>
          </AccordionItem>
        </Accordion>
      ) : null}
      <Accordion data-testid="database-row-page-content-section">
        <AccordionItem value="page-content">
          <AccordionControl>
            {t["com.myoxus.database.row_content.title"]()}
          </AccordionControl>
          <AccordionPanel>
            <DatabaseRowContent
              controller={contentController}
              showOpenCommand
            />
          </AccordionPanel>
        </AccordionItem>
      </Accordion>
      <Accordion
        value={activityOpen ? "activity" : null}
        onChange={(value) => onActivityOpenChange(value === "activity")}
        data-testid="database-row-activity-section"
      >
        <AccordionItem value="activity">
          <AccordionControl>
            {t["com.myoxus.database.row_menu.view-activity"]()}
          </AccordionControl>
          <AccordionPanel>
            <DatabaseRowActivityPanel
              active={activityOpen}
              taskDatabaseId={
                record.database.profileKind === DatabaseProfileKind.Project &&
                row.row.rowKind === "task"
                  ? record.database.id
                  : undefined
              }
              rowId={row.row.id}
              workspaceId={workspaceId}
            />
          </AccordionPanel>
        </AccordionItem>
      </Accordion>
    </Stack>
  );
}

export function DatabaseResolvedRowDetailPeekBody({
  canEdit,
  databaseId,
  onChanged,
  onOpenDoc,
  onPresentationReady,
  focusDue,
  focusReview,
  onReviewFocused,
  onOpenTask,
  headerActions,
  restoreAction,
  record,
  row,
  rows,
  viewId,
  workspaceId,
}: Omit<
  DatabaseRowDetailBodyProps,
  "activityOpen" | "contentController" | "includeTitle" | "onActivityOpenChange"
> & {
  onOpenDoc: (docId: string) => void;
}) {
  const [activityOpen, setActivityOpen] = useState(false);
  const contentController = useDatabaseRowContentController({
    canEdit,
    databaseId,
    onChanged,
    onOpenDoc,
    row,
    workspaceId,
  });
  return (
    <DatabaseRowDetailBody
      activityOpen={activityOpen}
      canEdit={canEdit}
      contentController={contentController}
      databaseId={databaseId}
      includeTitle
      headerActions={headerActions}
      restoreAction={restoreAction}
      onActivityOpenChange={setActivityOpen}
      onChanged={onChanged}
      onPresentationReady={onPresentationReady}
      focusDue={focusDue}
      focusReview={focusReview}
      onReviewFocused={onReviewFocused}
      onOpenTask={onOpenTask}
      record={record}
      row={row}
      rows={rows}
      viewId={viewId}
      workspaceId={workspaceId}
    />
  );
}

export function DatabaseRowDetailPeek({
  canEdit,
  databaseId,
  onChanged,
  onClose,
  onDelete,
  onOpenDoc,
  record,
  returnFocusRef,
  row,
  loadState = null,
  rows,
  viewId,
  workspaceId,
}: {
  canEdit: boolean;
  databaseId: string;
  onChanged: DatabaseChangeHandler;
  onClose: () => void;
  onDelete?: (row: DatabaseRowRecord) => Promise<unknown> | void;
  onOpenDoc: (docId: string) => void;
  record: DatabaseRecord;
  returnFocusRef: RefObject<HTMLElement | null>;
  row: DatabaseRowRecord | null;
  loadState?: DatabaseRowDetailLoadState | null;
  rows: DatabaseRowRecord[];
  viewId: string;
  workspaceId: string;
}) {
  const t = useI18n();
  const title = row
    ? record.database.profileKind === DatabaseProfileKind.Project &&
      row.row.rowKind === "task"
      ? t["com.myoxus.database.row_detail.task-title"]()
      : t["com.myoxus.database.row_detail.title"]()
    : loadState === "loading"
      ? t["Loading"]()
      : loadState === "forbidden"
        ? t["com.myoxus.database.row_detail.forbidden"]()
        : loadState === "missing"
          ? t["com.myoxus.database.row_detail.missing"]()
          : t["com.myoxus.database.row_detail.unavailable"]();
  const managedTask =
    record.database.profileKind === DatabaseProfileKind.Project &&
    row?.row.rowKind === "task";
  const headerActions = row ? (
    <DatabaseRowActionMenu
      row={row}
      record={record}
      onChanged={onChanged}
      canEdit={canEdit}
      showOpenDetails={false}
      onDelete={
        canEdit && onDelete
          ? () => {
              void Promise.resolve(onDelete(row)).then((result) => {
                if (result !== undefined) onClose();
              });
            }
          : undefined
      }
    />
  ) : undefined;
  const drawerHeaderTitle =
    !managedTask && headerActions ? (
      <Group justify="space-between" gap="xs" wrap="nowrap" w="100%">
        <MyoxusText component="span" lineClamp={2} typographySlot="card-title">
          {title}
        </MyoxusText>
        {headerActions}
      </Group>
    ) : (
      title
    );
  return (
    <Drawer
      open={Boolean(row) || Boolean(loadState)}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      position="right"
      size="lg"
      withOverlay={false}
      trapFocus={false}
      lockScroll={false}
      returnFocus={false}
      returnFocusRef={returnFocusRef}
      title={drawerHeaderTitle}
      closeButtonLabel={t["com.myoxus.peek-view-controls.close"]()}
      aria-label={t["com.myoxus.database.row.open-details"]()}
      data-myoxus-ui-role="detail-peek"
      data-testid="database-row-detail-peek"
    >
      {row ? (
        <DatabaseResolvedRowDetailPeekBody
          key={`${workspaceId}:${databaseId}:${row.row.id}`}
          headerActions={managedTask ? headerActions : undefined}
          canEdit={canEdit}
          databaseId={databaseId}
          onChanged={onChanged}
          onOpenDoc={onOpenDoc}
          record={record}
          row={row}
          rows={rows}
          viewId={viewId}
          workspaceId={workspaceId}
        />
      ) : loadState === "loading" ? (
        <Loading />
      ) : (
        <EmptyState
          data-testid={`database-row-detail-${loadState}`}
          title={title}
        />
      )}
    </Drawer>
  );
}
