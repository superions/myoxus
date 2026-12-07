/**
 * Templates — Assignments tab.
 *
 * Displays workspace template assignments showing which templates are
 * deployed to which workspaces and their current policy configuration.
 * Fetches live data from the templateRegistry GraphQL API.
 *
 * User enters a workspace ID to view its template assignments.
 * Supports assigning new templates and removing existing assignments.
 */
import { ProvisioningModeType, SelectionModeType } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  PlusIcon,
  RadarIcon,
  SearchIcon,
  Trash2Icon,
} from "@myoxus/icons/react";
import {
  Button,
  Group,
  Label,
  MetricStack,
  MonoText,
  Select,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsDetailHeader,
  SettingsEmptyState,
  SettingsListItemMeta,
  SettingsListItemTitle,
  SettingsNotice,
  SettingsSection,
  SettingsStatusText,
  SettingsSkeleton,
  Stack,
  SurfaceList,
  SurfaceListItem,
  SurfaceListItemMain,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useRef, useState } from "react";

import { WorkspacePicker } from "../../components/domain-pickers";
import { AdminConfirmModal } from "../../components/shared/admin-confirm-modal";
import { mutateWithToast } from "../../hooks/mutate-with-toast";
import { formatAdminDateTime } from "../../utils/locale-format";
import {
  assignTemplateToWorkspace,
  removeTemplateAssignment,
  setWorkspaceTemplateOverride,
  triggerTemplateDriftScan,
  useApplyTemplateManualUpdateMutation,
  useTemplateAssignmentsQuery,
  useTemplateCatalogQuery,
  useTemplateRegistryRevalidate,
  useTemplateRevisionsQuery,
  useWorkspaceTemplateInstancesQuery,
} from "./api";
import {
  TemplateEnabledBadge,
  TemplateProvisioningModeBadge,
  templateProvisioningModeLabel,
  templateRevisionStateLabel,
  TemplateSelectionModeBadge,
  templateSelectionModeLabel,
  templateStatusKind,
} from "./badges";
import { useConfirmTarget, useDisclosure } from "./dialog-controller";
import {
  templateDisplayLabel,
  templateDisplayTitle,
} from "./localized-builtins";

// ---------------------------------------------------------------------------
function formatDate(language: string | undefined, iso: string | null): string {
  return formatAdminDateTime(language, iso, "\u2014");
}

// ---------------------------------------------------------------------------
// Assign Template Dialog
// ---------------------------------------------------------------------------

interface AssignDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspaceId: string;
  existingAssignments?: any[];
  onSuccess: () => void;
}

function normalizeProvisioningMode(raw: unknown): ProvisioningModeType {
  const normalized = String(raw ?? "")
    .trim()
    .toLowerCase()
    .replaceAll("_", "");
  if (normalized === "manageduntillocaledit") {
    return ProvisioningModeType.ManagedUntilLocalEdit;
  }
  if (normalized === "manualupdate") {
    return ProvisioningModeType.ManualUpdate;
  }
  return ProvisioningModeType.SeedOnce;
}

function AssignTemplateDialog({
  open,
  onOpenChange,
  workspaceId,
  existingAssignments = [],
  onSuccess,
}: AssignDialogProps) {
  const i18n = useI18n();
  const [templateId, setTemplateId] = useState("");
  const [provisioningMode, setProvisioningMode] =
    useState<ProvisioningModeType>(ProvisioningModeType.SeedOnce);
  const [selectionMode, setSelectionMode] = useState<SelectionModeType>(
    SelectionModeType.Published,
  );
  const [selectedRevisionId, setSelectedRevisionId] = useState<string | null>(
    null,
  );
  const [isAssigning, setIsAssigning] = useState(false);

  useEffect(() => {
    if (!open) {
      setTemplateId("");
      setProvisioningMode(ProvisioningModeType.SeedOnce);
      setSelectionMode(SelectionModeType.Published);
      setSelectedRevisionId(null);
    }
  }, [open, workspaceId]);

  const catalogQuery = useTemplateCatalogQuery({
    skip: 0,
    take: 500,
  });
  const revisionsQuery = useTemplateRevisionsQuery(templateId || null, {
    skip: 0,
    take: 100,
  });
  const assignableTemplates = catalogQuery.entries.filter(
    (entry: any) =>
      !entry.status || templateStatusKind(entry.status) === "active",
  );
  const { revisions } = revisionsQuery;
  const usableRevisions = revisions.filter(
    (revision: any) =>
      revision.state === "Published" || revision.state === "Deprecated",
  );
  const existingDisabledPolicy = existingAssignments.find(
    (assignment: any) =>
      assignment.templateId === templateId && !assignment.isEnabled,
  );
  const selectedBundleRevision =
    selectionMode === SelectionModeType.PinnedRevision
      ? usableRevisions.find(
          (revision: any) => revision.id === selectedRevisionId,
        )
      : usableRevisions[0];
  const isGuideAssignment =
    selectedBundleRevision?.manifest?.purpose === "guide";

  const handleAssign = useCallback(async () => {
    if (
      !templateId ||
      (!existingDisabledPolicy &&
        selectionMode === SelectionModeType.PinnedRevision &&
        !selectedRevisionId)
    )
      return;
    setIsAssigning(true);
    const effectiveProvisioningMode = isGuideAssignment
      ? ProvisioningModeType.SeedOnce
      : provisioningMode;
    const result = await mutateWithToast<unknown>(
      () =>
        existingDisabledPolicy
          ? setWorkspaceTemplateOverride({
              workspaceId,
              templateId,
              isEnabled: true,
              provisioningMode: effectiveProvisioningMode,
            })
          : assignTemplateToWorkspace({
              workspaceId,
              templateId,
              provisioningMode: effectiveProvisioningMode,
              selectionMode,
              selectedRevisionId:
                selectionMode === SelectionModeType.PinnedRevision
                  ? (selectedRevisionId ?? undefined)
                  : undefined,
            }),
      i18n.t("admin.templates.action.assign.success"),
      i18n.t("admin.common.save-failed"),
    );
    setIsAssigning(false);
    if (result) {
      onOpenChange(false);
      setTemplateId("");
      setProvisioningMode(ProvisioningModeType.SeedOnce);
      setSelectionMode(SelectionModeType.Published);
      setSelectedRevisionId(null);
      onSuccess();
    }
  }, [
    templateId,
    workspaceId,
    existingDisabledPolicy,
    provisioningMode,
    isGuideAssignment,
    selectionMode,
    selectedRevisionId,
    onOpenChange,
    onSuccess,
    i18n,
  ]);

  return (
    <AdminConfirmModal
      open={open}
      onOpenChange={onOpenChange}
      title={i18n.t("admin.templates.action.assign.confirm.title")}
      description={
        <Stack>
          <Stack>
            <Label htmlFor="assign-template">
              {i18n.t("admin.templates.assignments.dialog.template-label")}
            </Label>
            <Select
              id="assign-template"
              value={templateId || null}
              onChange={(value) => {
                setTemplateId(value);
                const disabledPolicy = existingAssignments.find(
                  (assignment: any) =>
                    assignment.templateId === value && !assignment.isEnabled,
                );
                if (disabledPolicy) {
                  setSelectionMode(
                    disabledPolicy.selectionMode === "PINNED_REVISION" ||
                      disabledPolicy.selectionMode ===
                        SelectionModeType.PinnedRevision
                      ? SelectionModeType.PinnedRevision
                      : SelectionModeType.Published,
                  );
                  setSelectedRevisionId(
                    disabledPolicy.selectedRevisionId ?? null,
                  );
                  setProvisioningMode(
                    normalizeProvisioningMode(disabledPolicy.provisioningMode),
                  );
                } else {
                  setSelectionMode(SelectionModeType.Published);
                  setSelectedRevisionId(null);
                  setProvisioningMode(ProvisioningModeType.SeedOnce);
                }
              }}
              placeholder={i18n.t(
                "admin.templates.assignments.dialog.template-placeholder",
              )}
              data={assignableTemplates.map((t: any) => ({
                value: t.id,
                label: templateDisplayLabel(i18n, t),
              }))}
              controlMaxWidth="100%"
            />
            {catalogQuery.error ? (
              <SettingsNotice
                tone="error"
                title={i18n.t("com.myoxus.settings.common.load-error")}
              >
                <Stack>
                  <span>
                    {catalogQuery.error instanceof Error
                      ? catalogQuery.error.message
                      : String(catalogQuery.error)}
                  </span>
                  <Group>
                    <Button
                      type="button"
                      variant="plain"
                      onClick={() =>
                        void catalogQuery.mutate?.(undefined, {
                          throwOnError: false,
                        })
                      }
                    >
                      {i18n.t("admin.error.retry")}
                    </Button>
                  </Group>
                </Stack>
              </SettingsNotice>
            ) : null}
          </Stack>
          <Stack>
            <Label htmlFor="assign-selection">
              {i18n.t("admin.templates.assignments.dialog.selection-label")}
            </Label>
            <Select
              id="assign-selection"
              value={selectionMode}
              disabled={Boolean(existingDisabledPolicy)}
              onChange={(value) => {
                setSelectionMode(value as SelectionModeType);
                if (value !== SelectionModeType.PinnedRevision) {
                  setSelectedRevisionId(null);
                }
              }}
              data={[
                {
                  value: SelectionModeType.Published,
                  label: i18n.t("admin.templates.assignments.mode.published"),
                },
                {
                  value: SelectionModeType.PinnedRevision,
                  label: i18n.t(
                    "admin.templates.assignments.mode.pinned-revision",
                  ),
                },
              ]}
              controlMaxWidth="100%"
            />
          </Stack>
          {!existingDisabledPolicy &&
            selectionMode === SelectionModeType.PinnedRevision && (
              <Stack>
                <Label htmlFor="assign-revision">
                  {i18n.t("admin.templates.assignments.dialog.revision-label")}
                </Label>
                {revisionsQuery.error ? (
                  <SettingsNotice
                    tone="error"
                    title={i18n.t("com.myoxus.settings.common.load-error")}
                  >
                    <Stack>
                      <span>
                        {revisionsQuery.error instanceof Error
                          ? revisionsQuery.error.message
                          : String(revisionsQuery.error)}
                      </span>
                      <Group>
                        <Button
                          type="button"
                          variant="plain"
                          onClick={() =>
                            void revisionsQuery.mutate?.(undefined, {
                              throwOnError: false,
                            })
                          }
                        >
                          {i18n.t("admin.error.retry")}
                        </Button>
                      </Group>
                    </Stack>
                  </SettingsNotice>
                ) : revisionsQuery.isLoading ? (
                  <SettingsSkeleton />
                ) : (
                  <Select
                    id="assign-revision"
                    value={selectedRevisionId}
                    onChange={setSelectedRevisionId}
                    placeholder={i18n.t(
                      "admin.templates.assignments.dialog.revision-placeholder",
                    )}
                    data={usableRevisions.map((revision: any) => ({
                      value: revision.id,
                      label: `${revision.version} · ${templateRevisionStateLabel(i18n, revision.state)}`,
                    }))}
                    controlMaxWidth="100%"
                  />
                )}
              </Stack>
            )}
          <Stack>
            <Label htmlFor="assign-provisioning">
              {i18n.t("admin.templates.assignments.dialog.provisioning-label")}
            </Label>
            <Select
              id="assign-provisioning"
              value={
                isGuideAssignment
                  ? ProvisioningModeType.SeedOnce
                  : provisioningMode
              }
              disabled={isGuideAssignment}
              onChange={(value) =>
                setProvisioningMode(value as ProvisioningModeType)
              }
              data={[
                {
                  value: ProvisioningModeType.SeedOnce,
                  label: i18n.t("admin.templates.assignments.mode.seed-once"),
                },
                {
                  value: ProvisioningModeType.ManagedUntilLocalEdit,
                  label: i18n.t("admin.templates.assignments.mode.managed"),
                },
                {
                  value: ProvisioningModeType.ManualUpdate,
                  label: i18n.t(
                    "admin.templates.assignments.mode.manual-update",
                  ),
                },
              ]}
              controlMaxWidth="100%"
            />
          </Stack>
        </Stack>
      }
      confirmText={
        isAssigning
          ? i18n.t("admin.templates.assignments.dialog.assigning")
          : i18n.t("admin.templates.action.assign")
      }
      confirmButtonOptions={{
        disabled:
          isAssigning ||
          !templateId ||
          (!existingDisabledPolicy &&
            selectionMode === SelectionModeType.PinnedRevision &&
            (!selectedRevisionId ||
              revisionsQuery.isLoading ||
              Boolean(revisionsQuery.error))),
      }}
      onConfirm={handleAssign}
    />
  );
}

function ManualUpdateControl({
  workspaceId,
  templateId,
  instance,
  enabled,
}: {
  workspaceId: string;
  templateId: string;
  instance: any;
  enabled: boolean;
}) {
  const i18n = useI18n();
  const { revisions } = useTemplateRevisionsQuery(templateId, {
    skip: 0,
    take: 100,
  });
  const currentRevision = revisions.find(
    (revision: any) => revision.id === instance?.revisionId,
  );
  const isGuide =
    (currentRevision ?? revisions[0])?.manifest?.purpose === "guide";
  const usableRevisions = revisions.filter(
    (revision: any) =>
      (isGuide
        ? revision.manifest?.purpose === "guide"
        : revision.id !== instance?.revisionId) &&
      (revision.state === "Published" || revision.state === "Deprecated"),
  );
  const [selectedRevisionId, setSelectedRevisionId] = useState<string | null>(
    null,
  );
  const { trigger, isMutating } = useApplyTemplateManualUpdateMutation();
  const { revalidateAssignments, revalidateWorkspaceInstances } =
    useTemplateRegistryRevalidate();
  const applyingRef = useRef(false);
  const [isApplying, setIsApplying] = useState(false);
  const revisionId =
    selectedRevisionId &&
    usableRevisions.some((revision: any) => revision.id === selectedRevisionId)
      ? selectedRevisionId
      : (usableRevisions[0]?.id ?? null);

  if (!isGuide && (!instance || instance.state !== "UpdateAvailable"))
    return null;

  const applyUpdate = async () => {
    if (!revisionId || applyingRef.current) return;
    applyingRef.current = true;
    setIsApplying(true);
    try {
      const result = await mutateWithToast(
        () => trigger({ workspaceId, templateId, revisionId }),
        isGuide
          ? i18n.t("admin.templates.assignments.guide-copy.success")
          : i18n.t("admin.templates.assignments.manual-update.success"),
        i18n.t("admin.templates.assignments.manual-update.failed"),
      );
      if (result) {
        setSelectedRevisionId(null);
        await Promise.all([
          revalidateAssignments(workspaceId),
          revalidateWorkspaceInstances(workspaceId),
        ]);
      }
    } finally {
      applyingRef.current = false;
      setIsApplying(false);
    }
  };

  return (
    <Stack>
      {isGuide && (
        <SettingsStatusText>
          {i18n.t("admin.templates.assignments.guide-copy.hint")}
        </SettingsStatusText>
      )}
      <Group align="end" wrap="wrap">
        <Select
          value={revisionId}
          onChange={setSelectedRevisionId}
          data={usableRevisions.map((revision: any) => ({
            value: revision.id,
            label: `${revision.version} · ${templateRevisionStateLabel(i18n, revision.state)}`,
          }))}
          aria-label={i18n.t(
            "admin.templates.assignments.manual-update.revision-label",
          )}
        />
        <Button
          type="button"
          variant="primary"
          disabled={!enabled || isMutating || isApplying || !revisionId}
          onClick={applyUpdate}
        >
          {isGuide
            ? i18n.t("admin.templates.assignments.guide-copy.action")
            : i18n.t("admin.templates.assignments.manual-update.action")}
        </Button>
      </Group>
    </Stack>
  );
}

// ---------------------------------------------------------------------------
// Assignments list for a workspace
// ---------------------------------------------------------------------------

function AssignmentsList({ workspaceId }: { workspaceId: string }) {
  const i18n = useI18n();
  const assignmentsQuery = useTemplateAssignmentsQuery(workspaceId, {
    skip: 0,
    take: 500,
  });
  const catalogQuery = useTemplateCatalogQuery({
    skip: 0,
    take: 500,
  });
  const instancesQuery = useWorkspaceTemplateInstancesQuery(workspaceId);
  const { assignments } = assignmentsQuery;
  const { entries: templates } = catalogQuery;
  const { instances } = instancesQuery;
  const { revalidateAssignments, revalidateWorkspaceInstances } =
    useTemplateRegistryRevalidate();
  const templateById = new Map(
    templates.map((entry: any) => [entry.id, entry]),
  );

  const removeDialog = useConfirmTarget<{ id: string; templateId: string }>();
  const assignDialog = useDisclosure();
  const driftScanDialog = useDisclosure();
  const removeTarget = removeDialog.target;
  const clearRemoveDialog = removeDialog.clear;
  const closeDriftScanDialog = driftScanDialog.closeDialog;
  const [isDriftScanning, setIsDriftScanning] = useState(false);
  const enablingIdsRef = useRef(new Set<string>());
  const [enablingIds, setEnablingIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const removingIdsRef = useRef(new Set<string>());
  const [removingIds, setRemovingIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );

  const handleRemoveConfirm = useCallback(async () => {
    if (!removeTarget || removingIdsRef.current.has(removeTarget.id)) return;
    const targetId = removeTarget.id;
    clearRemoveDialog();
    removingIdsRef.current.add(targetId);
    setRemovingIds(new Set(removingIdsRef.current));
    try {
      const result = await mutateWithToast(
        () => removeTemplateAssignment(targetId),
        i18n.t("admin.templates.action.remove.success"),
        i18n.t("admin.common.save-failed"),
      );
      if (result) {
        revalidateAssignments(workspaceId).catch(() => {});
        revalidateWorkspaceInstances(workspaceId).catch(() => {});
      }
    } finally {
      removingIdsRef.current.delete(targetId);
      setRemovingIds(new Set(removingIdsRef.current));
    }
  }, [
    clearRemoveDialog,
    removeTarget,
    revalidateAssignments,
    revalidateWorkspaceInstances,
    workspaceId,
    i18n,
  ]);

  const handleAssignSuccess = useCallback(() => {
    revalidateAssignments(workspaceId).catch(() => {});
    revalidateWorkspaceInstances(workspaceId).catch(() => {});
  }, [revalidateAssignments, revalidateWorkspaceInstances, workspaceId]);

  const handleEnableAssignment = useCallback(
    async (templateId: string, title: string) => {
      if (enablingIdsRef.current.has(templateId)) return;
      enablingIdsRef.current.add(templateId);
      setEnablingIds(new Set(enablingIdsRef.current));
      try {
        const result = await mutateWithToast(
          () =>
            setWorkspaceTemplateOverride({
              workspaceId,
              templateId,
              isEnabled: true,
            }),
          i18n.t("admin.templates.catalog.toast.enabled", { title }),
          i18n.t("admin.common.save-failed"),
        );
        if (result) {
          revalidateAssignments(workspaceId).catch(() => {});
          revalidateWorkspaceInstances(workspaceId).catch(() => {});
        }
      } finally {
        enablingIdsRef.current.delete(templateId);
        setEnablingIds(new Set(enablingIdsRef.current));
      }
    },
    [i18n, revalidateAssignments, revalidateWorkspaceInstances, workspaceId],
  );

  const handleDriftScanConfirm = useCallback(async () => {
    closeDriftScanDialog();
    setIsDriftScanning(true);
    await mutateWithToast(
      () => triggerTemplateDriftScan(workspaceId),
      i18n.t("admin.templates.action.driftScan.success"),
      i18n.t("admin.common.save-failed"),
    );
    setIsDriftScanning(false);
  }, [closeDriftScanDialog, workspaceId, i18n]);

  const loadError =
    assignmentsQuery.error ?? catalogQuery.error ?? instancesQuery.error;
  const isLoading =
    assignmentsQuery.isLoading ||
    catalogQuery.isLoading ||
    instancesQuery.isLoading;

  if (loadError) {
    return (
      <SettingsNotice
        tone="error"
        title={i18n.t("com.myoxus.settings.common.load-error")}
      >
        <Stack>
          <span>
            {loadError instanceof Error ? loadError.message : String(loadError)}
          </span>
          <Group>
            <Button
              type="button"
              variant="plain"
              onClick={() => {
                void assignmentsQuery.mutate?.(undefined, {
                  throwOnError: false,
                });
                void catalogQuery.mutate?.(undefined, { throwOnError: false });
                void instancesQuery.mutate?.(undefined, {
                  throwOnError: false,
                });
              }}
            >
              {i18n.t("admin.error.retry")}
            </Button>
          </Group>
        </Stack>
      </SettingsNotice>
    );
  }

  if (isLoading && assignments.length === 0) {
    return (
      <Stack>
        <SettingsSkeleton />
      </Stack>
    );
  }

  return (
    <>
      <AdminConfirmModal
        open={removeDialog.open}
        onOpenChange={removeDialog.onOpenChange}
        title={i18n.t("admin.templates.action.remove.confirm.title")}
        description={i18n.t(
          "admin.templates.action.remove.confirm.description",
        )}
        confirmText={i18n.t("admin.templates.action.remove")}
        danger
        onConfirm={handleRemoveConfirm}
      />
      <AssignTemplateDialog
        open={assignDialog.open}
        onOpenChange={assignDialog.onOpenChange}
        workspaceId={workspaceId}
        existingAssignments={assignments}
        onSuccess={handleAssignSuccess}
      />
      <AdminConfirmModal
        open={driftScanDialog.open}
        onOpenChange={driftScanDialog.onOpenChange}
        title={i18n.t("admin.templates.action.driftScan.confirm.title")}
        description={i18n.t(
          "admin.templates.action.driftScan.confirm.description",
          { workspaceId },
        )}
        confirmText={i18n.t("admin.templates.action.driftScan")}
        onConfirm={handleDriftScanConfirm}
      />
      <Group align="center" justify="flex-end" wrap="wrap">
        <Button
          type="button"
          variant="plain"
          prefix={<RadarIcon />}
          disabled={isDriftScanning}
          onClick={driftScanDialog.openDialog}
        >
          {isDriftScanning
            ? i18n.t("admin.templates.assignments.scanning")
            : i18n.t("admin.templates.action.driftScan")}
        </Button>
        <Button
          type="button"
          variant="primary"
          prefix={<PlusIcon />}
          onClick={assignDialog.openDialog}
        >
          {i18n.t("admin.templates.action.assign")}
        </Button>
      </Group>
      {assignments.length === 0 ? (
        <SettingsEmptyState
          title={i18n.t("admin.templates.assignments.empty-title")}
          description={i18n.t("admin.templates.assignments.empty-hint")}
        />
      ) : (
        <SurfaceList data-testid="templates-assignments-soft-list">
          {assignments.map((entry: any) => {
            const catalogEntry = templateById.get(entry.templateId);
            const title = catalogEntry
              ? templateDisplayTitle(i18n, catalogEntry)
              : entry.templateId;
            const catalogAssignable =
              !catalogEntry?.status ||
              templateStatusKind(catalogEntry.status) === "active";
            return (
              <SurfaceListItem key={entry.id}>
                <Group align="flex-start" justify="space-between" wrap="wrap">
                  <SurfaceListItemMain grow>
                    <SettingsListItemTitle truncate>
                      {title}
                    </SettingsListItemTitle>
                    <SettingsListItemMeta lineClamp={2}>
                      {i18n.t("admin.templates.assignments.card.subtitle")}
                    </SettingsListItemMeta>
                    {entry.id ? (
                      <SettingsStatusText mono truncate>
                        <MonoText>{entry.id}</MonoText>
                      </SettingsStatusText>
                    ) : null}
                  </SurfaceListItemMain>
                  <Group align="center" wrap="wrap">
                    {!entry.isEnabled && catalogAssignable && (
                      <Button
                        type="button"
                        variant="plain"
                        disabled={enablingIds.has(entry.templateId)}
                        onClick={() =>
                          handleEnableAssignment(entry.templateId, title)
                        }
                      >
                        {i18n.t("admin.common.enable")}
                      </Button>
                    )}
                    <Button
                      type="button"
                      variant="destructive"
                      prefix={<Trash2Icon />}
                      disabled={removingIds.has(entry.id)}
                      onClick={() =>
                        removeDialog.request({
                          id: entry.id,
                          templateId: entry.templateId,
                        })
                      }
                    >
                      {i18n.t("admin.templates.action.remove")}
                    </Button>
                  </Group>
                </Group>
                <Group align="center" wrap="wrap">
                  <TemplateSelectionModeBadge mode={entry.selectionMode} />
                  <TemplateProvisioningModeBadge
                    mode={entry.provisioningMode}
                  />
                  <TemplateEnabledBadge enabled={entry.isEnabled} />
                </Group>
                {(entry.provisioningMode === "ManualUpdate" ||
                  entry.provisioningMode === "SeedOnce") && (
                  <ManualUpdateControl
                    workspaceId={workspaceId}
                    templateId={entry.templateId}
                    enabled={entry.isEnabled && catalogAssignable}
                    instance={instances.find(
                      (instance: any) =>
                        instance.templateId === entry.templateId,
                    )}
                  />
                )}
                <SettingsDefinitionList>
                  <SettingsDefinitionItem
                    label={i18n.t("admin.templates.assignments.col.selection")}
                  >
                    {entry.selectedRevisionId
                      ? `${templateSelectionModeLabel(i18n, entry.selectionMode)} · ${entry.selectedRevisionId}`
                      : templateSelectionModeLabel(i18n, entry.selectionMode)}
                  </SettingsDefinitionItem>
                  <SettingsDefinitionItem
                    label={i18n.t(
                      "admin.templates.assignments.col.provisioning",
                    )}
                  >
                    {templateProvisioningModeLabel(
                      i18n,
                      entry.provisioningMode,
                    )}
                  </SettingsDefinitionItem>
                  <SettingsDefinitionItem
                    label={i18n.t("admin.templates.assignments.col.enabled")}
                  >
                    {entry.isEnabled
                      ? i18n.t("admin.templates.badge.yes")
                      : i18n.t("admin.templates.badge.no")}
                  </SettingsDefinitionItem>
                  <SettingsDefinitionItem
                    label={i18n.t("admin.templates.assignments.col.updated")}
                  >
                    {formatDate(i18n.language, entry.updatedAt)}
                  </SettingsDefinitionItem>
                </SettingsDefinitionList>
              </SurfaceListItem>
            );
          })}
        </SurfaceList>
      )}
    </>
  );
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export function AssignmentsTab() {
  const i18n = useI18n();
  const [pickedWorkspaceId, setPickedWorkspaceId] = useState<string | null>(
    null,
  );
  const [activeWorkspaceId, setActiveWorkspaceId] = useState<string | null>(
    null,
  );

  const handleSearch = useCallback(() => {
    if (pickedWorkspaceId) {
      setActiveWorkspaceId(pickedWorkspaceId);
    }
  }, [pickedWorkspaceId]);

  const handleWorkspaceChange = useCallback((workspaceId: string | null) => {
    setPickedWorkspaceId(workspaceId);
    setActiveWorkspaceId(workspaceId);
  }, []);

  return (
    <Stack component="section">
      <SettingsDetailHeader
        title={i18n.t("admin.templates.assignments.title")}
        description={i18n.t("admin.templates.assignments.description")}
        actions={
          <MetricStack
            rows={[
              {
                label: i18n.t("admin.templates.assignments.metric.workspace"),
                value: activeWorkspaceId ? "01" : "00",
              },
              {
                label: i18n.t("admin.templates.assignments.metric.mode"),
                value: i18n.t("admin.templates.assignments.metric.picker"),
              },
            ]}
          />
        }
        headingLevel={2}
      />
      <Stack>
        <SettingsSection
          description={i18n.t("admin.templates.assignments.picker-hint")}
          actions={
            <Button
              type="button"
              variant="plain"
              prefix={<SearchIcon />}
              onClick={handleSearch}
              disabled={!pickedWorkspaceId}
            >
              {i18n.t("admin.common.search")}
            </Button>
          }
        >
          <WorkspacePicker
            value={pickedWorkspaceId}
            onChange={handleWorkspaceChange}
            placeholder={i18n.t(
              "admin.templates.assignments.search-placeholder",
            )}
            data-testid="templates-assignment-workspace-picker"
          />
        </SettingsSection>

        {activeWorkspaceId ? (
          <AssignmentsList
            key={activeWorkspaceId}
            workspaceId={activeWorkspaceId}
          />
        ) : (
          <SettingsEmptyState
            title={i18n.t("admin.templates.assignments.empty-workspace-title")}
            description={i18n.t(
              "admin.templates.assignments.enter-workspace-hint",
            )}
          />
        )}
      </Stack>
    </Stack>
  );
}
