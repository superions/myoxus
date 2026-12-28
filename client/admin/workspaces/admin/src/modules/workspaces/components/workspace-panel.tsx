/**
 * Right-panel detail view for a single workspace in the admin workspaces module.
 *
 * Loads full workspace details (members, flags, feature flags, metrics) and
 * allows admins to toggle boolean flags, rename the workspace, and manage
 * feature entitlements. Dirty-change tracking is surfaced via the right panel header.
 */
import {
  adminAssignOrganizationUnitWorkspaceMutation,
  type AdminAuditLogEntryType,
  adminAuditLogQuery,
  adminDeleteWorkspaceMutation,
  adminTriggerWorkspaceReindexMutation,
  adminUnassignOrganizationUnitWorkspaceMutation,
  adminUpdateWorkspaceMutation,
  adminWorkspaceOrganizationUnitWorkspacesQuery,
  adminWorkspaceQuery,
  adminWorkspacesListQuery,
  type FeatureType,
  OrganizationUnitWorkspaceRelationshipEnum,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { CloseIcon, UnlinkIcon } from "@myoxus/icons/react";
import {
  Badge,
  Button,
  FormSelect,
  IconButton,
  Group,
  NumberInput,
  Progress,
  SettingsEmptyState,
  SettingsDetailHeader,
  SettingsListItemMeta,
  SettingsListItemTitle,
  SettingsNotice,
  SettingsSkeleton,
  notify,
  SettingsHeadingGroup,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsStatusText,
  SettingsToolbar,
  Stack,
  SimpleGrid,
  SurfaceListItemMain,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Table,
  TableHeader,
  TableHead,
  TableBody,
  TableRow,
  TableCell,
  TableScrollContainer,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { OuPicker } from "../../../components/domain-pickers";
import { AdminConfirmModal } from "../../../components/shared/admin-confirm-modal";
import { AdminTypeConfirmModal } from "../../../components/shared/admin-type-confirm-modal";
import { useMutateQueryResource, useMutation } from "../../../use-mutation";
import { useQuery } from "../../../use-query";
import {
  formatAdminDate,
  formatAdminDateTime,
} from "../../../utils/locale-format";
import { eventLabel } from "../../audit-log/audit-labels";
import { useServerConfig } from "../../common";
import {
  useTemplateAssignmentsQuery,
  useTemplateCatalogQuery,
  useWorkspaceTemplateInstancesQuery,
} from "../../templates/api";
import {
  type TemplateInstanceState,
  TemplateInstanceStateBadge,
  TemplateKindBadge,
} from "../../templates/badges";
import {
  isDiagramCatalogEntry,
  isPresentationCatalogEntry,
} from "../../templates/format-adapters";
import { templateDisplayTitle } from "../../templates/localized-builtins";
import {
  adminEditableWorkspaceFeatures,
  mergeEditableWorkspaceFeatureSelection,
} from "../feature-visibility";
import type { WorkspaceDetail } from "../schema";
import { formatBytes } from "../utils";
import { WorkspaceBasicsTab } from "./workspace-basics-tab";
import { WorkspaceBrandingTab } from "./workspace-branding-tab";
import { WorkspaceMembersSection } from "./workspace-panel-members";
import { WorkspaceQuotaInspector } from "./workspace-quota-inspector";
import { WorkspaceTemplateDrawer } from "./workspace-template-drawer";

const DRAWER_TABS = [
  "basics",
  "members",
  "branding",
  "ou-link",
  "quota",
  "audit",
] as const;

type WorkspaceDrawerTab = (typeof DRAWER_TABS)[number];

function organizationWorkspaceRelationshipKey(
  value: OrganizationUnitWorkspaceRelationshipEnum | string,
) {
  return String(value).toLowerCase();
}

/**
 * Entry point for the workspace detail panel.
 * Fetches workspace data by ID and renders `WorkspacePanelContent` once loaded,
 * or a "not found" state if the workspace no longer exists.
 */
export function WorkspacePanel({
  workspaceId,
  onClose,
  initialTab = "basics",
  onDirtyChange,
}: {
  workspaceId: string;
  onClose: () => void;
  initialTab?: WorkspaceDrawerTab;
  onDirtyChange?: (dirty: boolean) => void;
}) {
  const i18n = useI18n();
  const { data, error, isLoading, mutate } = useQuery({
    query: adminWorkspaceQuery,
    variables: {
      id: workspaceId,
      memberSkip: 0,
      memberTake: 20,
    },
  });
  const workspace = data?.admin.adminWorkspace;

  const closeAction = (
    <Button
      type="button"
      aria-label={i18n.t("admin.common.close")}
      variant="secondary"
      onClick={onClose}
      prefix={<CloseIcon aria-hidden />}
    >
      {i18n.t("admin.common.close")}
    </Button>
  );

  if (error) {
    return (
      <Stack component="section">
        <SettingsDetailHeader
          title={i18n.t("admin.workspaces.panel.title")}
          actions={closeAction}
        />
        <SettingsNotice
          tone="error"
          title={i18n.t("com.myoxus.settings.common.load-error")}
        >
          <Stack>
            <span>
              {error instanceof Error ? error.message : String(error)}
            </span>
            <Group>
              <Button
                type="button"
                variant="plain"
                onClick={() =>
                  void mutate?.(undefined, { throwOnError: false })
                }
              >
                {i18n.t("admin.error.retry")}
              </Button>
            </Group>
          </Stack>
        </SettingsNotice>
      </Stack>
    );
  }

  if (isLoading || !data) {
    return (
      <Stack component="section">
        <SettingsDetailHeader
          title={i18n.t("admin.workspaces.panel.title")}
          actions={closeAction}
        />
        <SettingsEmptyState title={i18n.t("admin.common.loading")} />
      </Stack>
    );
  }

  if (!workspace) {
    return (
      <Stack component="section">
        <SettingsDetailHeader
          title={i18n.t("admin.workspaces.panel.title")}
          actions={closeAction}
        />
        <SettingsEmptyState
          title={i18n.t("admin.workspaces.panel.not-found")}
        />
      </Stack>
    );
  }

  return (
    <WorkspacePanelContent
      key={workspace.id}
      workspace={workspace}
      onClose={onClose}
      initialTab={initialTab}
      onDirtyChange={onDirtyChange}
    />
  );
}

function WorkspacePanelContent({
  workspace,
  onClose,
  initialTab,
  onDirtyChange,
}: {
  workspace: WorkspaceDetail;
  onClose: () => void;
  initialTab: WorkspaceDrawerTab;
  onDirtyChange?: (dirty: boolean) => void;
}) {
  const i18n = useI18n();
  const serverConfig = useServerConfig();
  const revalidate = useMutateQueryResource();
  const { trigger: updateWorkspace, isMutating } = useMutation({
    mutation: adminUpdateWorkspaceMutation,
  });
  const { trigger: triggerReindex } = useMutation({
    mutation: adminTriggerWorkspaceReindexMutation,
  });
  const { trigger: triggerDeleteWorkspace } = useMutation({
    mutation: adminDeleteWorkspaceMutation,
  });

  const [reindexDialogOpen, setReindexDialogOpen] = useState(false);
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);

  const handleReindex = useCallback(async () => {
    try {
      await triggerReindex({ workspaceId: workspace.id });
      notify.success({ title: i18n.t("admin.workspace.reindex-success") });
      setReindexDialogOpen(false);
    } catch (e) {
      notify.error({
        title: i18n.t("admin.workspace.reindex-error", {
          message: (e as Error).message,
        }),
      });
    }
  }, [triggerReindex, workspace.id, i18n]);

  const handleDeleteWorkspace = useCallback(async () => {
    try {
      await triggerDeleteWorkspace({ id: workspace.id });
      notify.success({ title: i18n.t("admin.workspace.delete-success") });
      setDeleteDialogOpen(false);
      await revalidate(adminWorkspacesListQuery);
      onClose();
    } catch (e) {
      notify.error({
        title: i18n.t("admin.workspace.delete-error", {
          message: (e as Error).message,
        }),
      });
    }
  }, [triggerDeleteWorkspace, workspace.id, i18n, revalidate, onClose]);

  // Storage quota: bytes from server, displayed as MB in the UI
  const rawQuotaBytes: number | null =
    "storageQuotaBytes" in workspace
      ? (workspace as any).storageQuotaBytes
      : null;
  const rawQuotaUsed: number =
    "storageQuotaUsed" in workspace
      ? (workspace as any).storageQuotaUsed
      : ((workspace as any).snapshotSize ?? 0) +
        ((workspace as any).blobSize ?? 0);

  const featureIdentity = JSON.stringify([...workspace.features].sort());
  const serverFeatures = useMemo(
    () => JSON.parse(featureIdentity) as FeatureType[],
    [featureIdentity],
  );
  const normalizedWorkspace = useMemo(
    () => ({
      features: serverFeatures,
      flags: {
        public: workspace.public,
        enableAi: workspace.enableAi,
        enableSharing: workspace.enableSharing,
        enableUrlPreview: workspace.enableUrlPreview,
        enableDocEmbedding: workspace.enableDocEmbedding,
        name: workspace.name ?? "",
      },
      storageQuotaMb:
        rawQuotaBytes != null
          ? Math.round(rawQuotaBytes / (1024 * 1024))
          : null,
    }),
    [
      serverFeatures,
      workspace.public,
      workspace.enableAi,
      workspace.enableSharing,
      workspace.enableUrlPreview,
      workspace.enableDocEmbedding,
      workspace.name,
      rawQuotaBytes,
    ],
  );

  const [featureSelection, setFeatureSelection] = useState<FeatureType[]>(
    normalizedWorkspace.features,
  );
  const [flags, setFlags] = useState(normalizedWorkspace.flags);
  const [storageQuotaMb, setStorageQuotaMb] = useState<number | null>(
    normalizedWorkspace.storageQuotaMb,
  );
  const [baseline, setBaseline] = useState(normalizedWorkspace);
  const acceptedServerSnapshot = useRef(normalizedWorkspace);
  const editableWorkspaceFeatures = useMemo(
    () =>
      adminEditableWorkspaceFeatures(
        serverConfig?.availableWorkspaceFeatures ?? [],
      ),
    [serverConfig?.availableWorkspaceFeatures],
  );

  const hasChanges = useMemo(() => {
    return (
      flags.public !== baseline.flags.public ||
      flags.enableAi !== baseline.flags.enableAi ||
      flags.enableSharing !== baseline.flags.enableSharing ||
      flags.enableUrlPreview !== baseline.flags.enableUrlPreview ||
      flags.enableDocEmbedding !== baseline.flags.enableDocEmbedding ||
      flags.name !== baseline.flags.name ||
      storageQuotaMb !== baseline.storageQuotaMb ||
      featureSelection.length !== baseline.features.length ||
      featureSelection.some((f) => !baseline.features.includes(f))
    );
  }, [baseline, featureSelection, flags, storageQuotaMb]);

  useEffect(() => {
    // Inventory/filter renders and refreshed metrics must not replace a draft.
    // Adopt refreshed editable values only once the operator is no longer dirty.
    if (hasChanges || acceptedServerSnapshot.current === normalizedWorkspace)
      return;
    acceptedServerSnapshot.current = normalizedWorkspace;
    setFeatureSelection(normalizedWorkspace.features);
    setFlags(normalizedWorkspace.flags);
    setStorageQuotaMb(normalizedWorkspace.storageQuotaMb);
    setBaseline(normalizedWorkspace);
  }, [normalizedWorkspace, hasChanges]);

  useEffect(() => {
    onDirtyChange?.(hasChanges);
    return () => onDirtyChange?.(false);
  }, [hasChanges, onDirtyChange]);

  const discardChanges = () => {
    setFlags(baseline.flags);
    setFeatureSelection(baseline.features);
    setStorageQuotaMb(baseline.storageQuotaMb);
  };

  const handleFeaturesChange = useCallback(
    (features: FeatureType[]) => {
      setFeatureSelection((currentSelection) =>
        mergeEditableWorkspaceFeatureSelection(
          currentSelection,
          editableWorkspaceFeatures,
          features,
        ),
      );
    },
    [editableWorkspaceFeatures],
  );

  const savingRef = useRef(false);
  const [isSaving, setIsSaving] = useState(false);

  const handleSave = useCallback(() => {
    if (savingRef.current) return;
    savingRef.current = true;
    setIsSaving(true);
    const update = async () => {
      try {
        await updateWorkspace({
          input: {
            id: workspace.id,
            public: flags.public,
            enableAi: flags.enableAi,
            enableSharing: flags.enableSharing,
            enableUrlPreview: flags.enableUrlPreview,
            enableDocEmbedding: flags.enableDocEmbedding,
            name: flags.name || null,
            features: featureSelection,
            ...(storageQuotaMb !== baseline.storageQuotaMb
              ? {
                  storageQuotaBytes:
                    storageQuotaMb != null
                      ? storageQuotaMb * 1024 * 1024
                      : null,
                }
              : {}),
          },
        });
        await Promise.all([
          revalidate(adminWorkspacesListQuery),
          revalidate(adminWorkspaceQuery, (vars) => vars?.id === workspace.id),
        ]);
        notify.success({
          title: i18n.t("admin.workspaces.panel.update-success"),
        });
        setBaseline({
          flags: { ...flags },
          features: [...featureSelection],
          storageQuotaMb,
        });
      } catch (e) {
        notify.error({
          title: i18n.t("admin.workspaces.panel.update-failed", {
            message: (e as Error).message,
          }),
        });
      } finally {
        savingRef.current = false;
        setIsSaving(false);
      }
    };
    update().catch(() => {});
  }, [
    baseline.storageQuotaMb,
    featureSelection,
    flags,
    i18n,
    revalidate,
    setBaseline,
    storageQuotaMb,
    updateWorkspace,
    workspace.id,
  ]);
  const saveBusy = isMutating || isSaving;
  const drawerTabItems = useMemo(
    () =>
      DRAWER_TABS.map((tab) => ({
        value: tab,
        label: i18n.t(`admin.workspaces.drawer.tab.${tab}` as never),
        testId: `workspace-drawer-tab-${tab}`,
      })),
    [i18n],
  );

  return (
    <Stack component="section" data-testid="workspace-detail-content">
      <SettingsDetailHeader
        title={workspace.name?.trim() || workspace.id}
        headingLevel={2}
        description={
          hasChanges ? i18n.t("admin.state.unsaved-changes") : undefined
        }
        actions={
          <>
            {hasChanges ? (
              <Button
                variant="secondary"
                onClick={discardChanges}
                disabled={saveBusy}
              >
                {i18n.t("admin.common.discard-changes")}
              </Button>
            ) : null}
            <IconButton
              size="custom"
              icon={<CloseIcon aria-hidden />}
              aria-label={i18n.t("admin.common.close")}
              tooltip={i18n.t("admin.common.close")}
              onClick={onClose}
              disabled={saveBusy}
            />
            <Button
              variant="primary"
              onClick={handleSave}
              disabled={!hasChanges || saveBusy}
              loading={saveBusy}
            >
              {i18n.t("admin.common.save")}
            </Button>
          </>
        }
      />
      <Tabs defaultValue={initialTab} layout="embedded">
        <TabsList variant="panel" data-testid="workspace-drawer-tabs-nav">
          {drawerTabItems.map((item) => (
            <TabsTrigger
              key={item.value}
              value={item.value}
              variant="panel"
              data-testid={item.testId}
            >
              {item.label}
            </TabsTrigger>
          ))}
        </TabsList>
        <TabsContent
          value="basics"
          layout="stack"
          data-testid="workspace-drawer-panel-basics"
        >
          <WorkspaceBasicsTab
            workspace={workspace}
            flags={flags}
            setFlags={setFlags}
            featureSelection={featureSelection}
            availableFeatures={editableWorkspaceFeatures}
            onFeaturesChange={handleFeaturesChange}
            onReindex={() => setReindexDialogOpen(true)}
            onDelete={() => setDeleteDialogOpen(true)}
            templates={
              workspace.memberCount > 1 ? (
                <WorkspaceTemplatesSection workspaceId={workspace.id} />
              ) : undefined
            }
          />
        </TabsContent>

        <TabsContent
          value="members"
          layout="stack"
          data-testid="workspace-drawer-panel-members"
        >
          <WorkspaceMembersSection
            workspaceId={workspace.id}
            ownerId={workspace.owner?.id ?? null}
          />
        </TabsContent>

        <TabsContent
          value="branding"
          layout="stack"
          data-testid="workspace-drawer-panel-branding"
        >
          <WorkspaceBrandingTab
            workspaceId={workspace.id}
            workspaceName={workspace.name}
          />
        </TabsContent>

        <TabsContent
          value="ou-link"
          layout="stack"
          data-testid="workspace-drawer-panel-ou-link"
        >
          <WorkspaceOuLinkSection
            workspaceId={workspace.id}
            workspaceName={workspace.name}
          />
        </TabsContent>

        <TabsContent
          value="quota"
          layout="stack"
          data-testid="workspace-drawer-panel-quota"
        >
          <Stack component="section">
            <SettingsSectionHeading level={3}>
              {i18n.t("admin.workspaces.panel.storage-quota")}
            </SettingsSectionHeading>
            <StorageQuotaSection
              usedBytes={rawQuotaUsed}
              quotaMb={storageQuotaMb}
              onQuotaChange={setStorageQuotaMb}
            />
            <WorkspaceQuotaInspector workspaceId={workspace.id} />
          </Stack>
        </TabsContent>

        <TabsContent
          value="audit"
          layout="stack"
          data-testid="workspace-drawer-panel-audit"
        >
          <WorkspaceAuditSection workspaceId={workspace.id} />
        </TabsContent>

        {/* Reindex confirmation dialog */}
        <AdminConfirmModal
          open={reindexDialogOpen}
          onOpenChange={setReindexDialogOpen}
          title={i18n.t("admin.workspace.reindex-confirm-title")}
          description={i18n.t("admin.workspace.reindex-confirm-desc")}
          confirmText={i18n.t("admin.workspace.reindex")}
          onConfirm={handleReindex}
          onCancel={() => setReindexDialogOpen(false)}
        />

        {/* Delete confirmation dialog — requires typing workspace name */}
        <AdminTypeConfirmModal
          open={deleteDialogOpen}
          onOpenChange={setDeleteDialogOpen}
          title={i18n.t("admin.workspace.delete-confirm-title")}
          description={i18n.t("admin.workspace.delete-confirm-desc")}
          targetText={workspace.name ?? workspace.id}
          inputPlaceholder={i18n.t(
            "admin.workspace.delete-confirm-placeholder",
          )}
          confirmText={i18n.t("admin.workspace.delete")}
          onConfirm={handleDeleteWorkspace}
          onCancel={() => setDeleteDialogOpen(false)}
        />
      </Tabs>
    </Stack>
  );
}

function WorkspaceOuLinkSection({
  workspaceId,
  workspaceName,
}: {
  workspaceId: string;
  workspaceName: string | null;
}) {
  const i18n = useI18n();
  const revalidate = useMutateQueryResource();
  const { data, isLoading } = useQuery(
    {
      query: adminWorkspaceOrganizationUnitWorkspacesQuery,
      variables: { workspaceId },
    },
    { keepPreviousData: true },
  );
  const { trigger: assignWorkspace, isMutating: isAssigning } = useMutation({
    mutation: adminAssignOrganizationUnitWorkspaceMutation,
  });
  const { trigger: unassignWorkspace, isMutating: isUnassigning } = useMutation(
    {
      mutation: adminUnassignOrganizationUnitWorkspaceMutation,
    },
  );
  const [selectedUnitId, setSelectedUnitId] = useState<string | null>(null);
  const [relationship, setRelationship] =
    useState<OrganizationUnitWorkspaceRelationshipEnum>(
      OrganizationUnitWorkspaceRelationshipEnum.Managed,
    );
  const assigningRef = useRef(false);
  const [isAssigningPending, setIsAssigningPending] = useState(false);
  const unassigningRef = useRef(false);
  const [isUnassigningPending, setIsUnassigningPending] = useState(false);
  const links = data?.admin?.workspaceOrganizationUnitWorkspaces ?? [];

  const refreshLinks = useCallback(
    () =>
      revalidate(
        adminWorkspaceOrganizationUnitWorkspacesQuery,
        (vars: { workspaceId?: string } | undefined) =>
          vars?.workspaceId === workspaceId,
      ),
    [revalidate, workspaceId],
  );

  const handleAssign = useCallback(async () => {
    if (!selectedUnitId || assigningRef.current) return;
    assigningRef.current = true;
    setIsAssigningPending(true);
    try {
      await assignWorkspace({
        input: {
          unitId: selectedUnitId,
          workspaceId,
          relationship,
        },
      });
      notify.success({
        title: i18n.t("admin.workspaces.drawer.ou-link.add-success"),
      });
      setSelectedUnitId(null);
      await refreshLinks();
    } catch (e) {
      notify.error({
        title: i18n.t("admin.workspaces.drawer.ou-link.add-failed", {
          message: (e as Error).message,
        }),
      });
    } finally {
      assigningRef.current = false;
      setIsAssigningPending(false);
    }
  }, [
    assignWorkspace,
    i18n,
    refreshLinks,
    relationship,
    selectedUnitId,
    workspaceId,
  ]);

  const handleUnassign = useCallback(
    async (
      unitId: string,
      linkRelationship: OrganizationUnitWorkspaceRelationshipEnum,
    ) => {
      if (unassigningRef.current) return;
      unassigningRef.current = true;
      setIsUnassigningPending(true);
      try {
        await unassignWorkspace({
          unitId,
          workspaceId,
          relationship: linkRelationship,
        });
        notify.success({
          title: i18n.t("admin.workspaces.drawer.ou-link.remove-success"),
        });
        await refreshLinks();
      } catch (e) {
        notify.error({
          title: i18n.t("admin.workspaces.drawer.ou-link.remove-failed", {
            message: (e as Error).message,
          }),
        });
      } finally {
        unassigningRef.current = false;
        setIsUnassigningPending(false);
      }
    },
    [i18n, refreshLinks, unassignWorkspace, workspaceId],
  );

  const handleRelationshipChange = useCallback(
    async (
      unitId: string,
      nextRelationship: OrganizationUnitWorkspaceRelationshipEnum,
    ) => {
      if (assigningRef.current) return;
      assigningRef.current = true;
      setIsAssigningPending(true);
      try {
        await assignWorkspace({
          input: {
            unitId,
            workspaceId,
            relationship: nextRelationship,
          },
        });
        notify.success({
          title: i18n.t("admin.workspaces.panel.update-success"),
        });
        await refreshLinks();
      } catch (e) {
        notify.error({
          title: i18n.t("admin.workspaces.drawer.ou-link.add-failed", {
            message: (e as Error).message,
          }),
        });
      } finally {
        assigningRef.current = false;
        setIsAssigningPending(false);
      }
    },
    [assignWorkspace, i18n, refreshLinks, workspaceId],
  );
  const assignBusy = isAssigning || isAssigningPending;
  const unassignBusy = isUnassigning || isUnassigningPending;

  const relationshipLabel = useCallback(
    (value: OrganizationUnitWorkspaceRelationshipEnum) =>
      i18n.t(
        `admin.workspaces.drawer.ou-link.relationship-${organizationWorkspaceRelationshipKey(value)}` as never,
      ),
    [i18n],
  );

  return (
    <Stack component="section">
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={3}>
          {i18n.t("admin.workspaces.drawer.ou-link.title")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.workspaces.drawer.ou-link.description", {
            name: workspaceName ?? workspaceId,
          })}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      <SimpleGrid cols={2}>
        <OuPicker
          label={i18n.t("admin.workspaces.drawer.ou-link.unit-label")}
          value={selectedUnitId}
          onChange={setSelectedUnitId}
          placeholder={i18n.t(
            "admin.workspaces.drawer.ou-link.unit-placeholder",
          )}
          data-testid="workspace-ou-picker"
        />
        <FormSelect
          label={i18n.t("admin.workspaces.drawer.ou-link.relationship-label")}
          value={relationship}
          onChange={(value) =>
            setRelationship(value as OrganizationUnitWorkspaceRelationshipEnum)
          }
          aria-label={i18n.t(
            "admin.workspaces.drawer.ou-link.relationship-label",
          )}
          data={Object.values(OrganizationUnitWorkspaceRelationshipEnum).map(
            (value) => ({
              value,
              label: relationshipLabel(value),
            }),
          )}
          data-testid="workspace-ou-relationship-select"
        />
      </SimpleGrid>
      <Group justify="flex-end">
        <Button
          type="button"
          disabled={!selectedUnitId || assignBusy}
          onClick={handleAssign}
          data-testid="workspace-ou-assign-btn"
        >
          {i18n.t("admin.workspaces.drawer.ou-link.add")}
        </Button>
      </Group>

      {isLoading ? (
        <SettingsStatusText>{i18n.t("admin.state.loading")}</SettingsStatusText>
      ) : links.length === 0 ? (
        <SettingsEmptyState
          title={i18n.t("admin.workspaces.drawer.ou-link.none")}
        />
      ) : (
        <TableScrollContainer>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>
                  {i18n.t("admin.workspaces.drawer.ou-link.unit-label")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.workspaces.drawer.ou-link.relationship-label")}
                </TableHead>
                <TableHead>{i18n.t("admin.common.actions")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {links.map((link) => (
                <TableRow key={`${link.unitId}-${link.relationship}`}>
                  <TableCell>
                    <SettingsListItemTitle truncate>
                      {link.unitName ?? link.unitId}
                    </SettingsListItemTitle>
                    <SettingsListItemMeta truncate>
                      {link.unitSlug ?? link.unitId}
                    </SettingsListItemMeta>
                  </TableCell>
                  <TableCell>
                    <FormSelect
                      value={link.relationship}
                      onChange={(value) =>
                        handleRelationshipChange(
                          link.unitId,
                          value as OrganizationUnitWorkspaceRelationshipEnum,
                        )
                      }
                      aria-label={i18n.t(
                        "admin.workspaces.drawer.ou-link.relationship-label",
                      )}
                      data={Object.values(
                        OrganizationUnitWorkspaceRelationshipEnum,
                      ).map((value) => ({
                        value,
                        label: relationshipLabel(value),
                      }))}
                      disabled={assignBusy}
                      data-testid={`workspace-ou-link-relationship-${link.unitId}`}
                    />
                  </TableCell>
                  <TableCell>
                    <IconButton
                      icon={<UnlinkIcon aria-hidden />}
                      aria-label={i18n.t(
                        "admin.workspaces.drawer.ou-link.remove",
                      )}
                      tooltip={i18n.t("admin.workspaces.drawer.ou-link.remove")}
                      type="button"
                      variant="plain"
                      disabled={unassignBusy}
                      onClick={() =>
                        handleUnassign(link.unitId, link.relationship)
                      }
                      data-testid={`workspace-ou-unassign-${link.unitId}`}
                    />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableScrollContainer>
      )}
    </Stack>
  );
}

function WorkspaceAuditSection({ workspaceId }: { workspaceId: string }) {
  const i18n = useI18n();
  const { data, isLoading } = useQuery(
    {
      query: adminAuditLogQuery,
      variables: {
        filter: { targetType: "workspace", targetId: workspaceId },
        limit: 12,
        offset: 0,
      },
    },
    { keepPreviousData: true },
  );
  const entries: AdminAuditLogEntryType[] = data?.admin?.adminAuditLog ?? [];

  return (
    <Stack component="section">
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={3}>
          {i18n.t("admin.workspaces.drawer.audit.title")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.workspaces.drawer.audit.description")}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      {isLoading ? (
        <SettingsStatusText>{i18n.t("admin.state.loading")}</SettingsStatusText>
      ) : entries.length === 0 ? (
        <SettingsEmptyState
          title={i18n.t("admin.workspaces.drawer.audit.none")}
        />
      ) : (
        <TableScrollContainer>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{i18n.t("admin.audit-log.col.eventKey")}</TableHead>
                <TableHead>{i18n.t("admin.audit-log.col.actor")}</TableHead>
                <TableHead>{i18n.t("admin.audit-log.col.time")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {entries.map((entry) => (
                <TableRow key={entry.id}>
                  <TableCell>{eventLabel(entry.eventKey, i18n.t)}</TableCell>
                  <TableCell>
                    {entry.actor?.label ??
                      i18n.t("admin.workspaces.drawer.audit.system-actor")}
                  </TableCell>
                  <TableCell>
                    {formatAdminDateTime(i18n.language, entry.createdAt)}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableScrollContainer>
      )}
    </Stack>
  );
}

function StorageQuotaSection({
  usedBytes,
  quotaMb,
  onQuotaChange,
}: {
  usedBytes: number;
  quotaMb: number | null;
  onQuotaChange: (value: number | null) => void;
}) {
  const i18n = useI18n();
  const usedMb = usedBytes / (1024 * 1024);
  const percent =
    quotaMb != null && quotaMb > 0
      ? Math.min(100, (usedMb / quotaMb) * 100)
      : 0;
  return (
    <>
      <SettingsListItemMeta>
        {quotaMb != null
          ? i18n.t("admin.workspaces.panel.storage-quota-used", {
              used: formatBytes(usedBytes, i18n.language),
              total: formatBytes(quotaMb * 1024 * 1024, i18n.language),
            })
          : i18n.t("admin.workspaces.panel.storage-quota-no-limit")}
      </SettingsListItemMeta>
      {quotaMb != null ? (
        <Progress
          value={percent}
          showValueLabel={false}
          ariaLabel={i18n.t("admin.workspaces.panel.storage-quota")}
        />
      ) : null}
      <NumberInput
        label={i18n.t("admin.workspaces.panel.quota-override-label")}
        min={0}
        aria-label={i18n.t("admin.workspaces.panel.quota-override-label")}
        value={quotaMb ?? ""}
        onChange={(val) => {
          onQuotaChange(val === "" ? null : Math.max(0, Number(val) || 0));
        }}
      />
      {quotaMb != null ? (
        <Group>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => onQuotaChange(null)}
          >
            {i18n.t("admin.workspaces.panel.quota-clear")}
          </Button>
        </Group>
      ) : null}
    </>
  );
}

/**
 * Templates section for the workspace detail panel.
 * Loading and error states are handled inline via SWR query state.
 */
function WorkspaceTemplatesSection({ workspaceId }: { workspaceId: string }) {
  return <WorkspaceTemplatesSectionContent workspaceId={workspaceId} />;
}

/**
 * Inner content component that performs the GraphQL queries.
 * Rendered inside Suspense so the parent shows a loading fallback
 * while data is being fetched.
 */
function WorkspaceTemplatesSectionContent({
  workspaceId,
}: {
  workspaceId: string;
}) {
  const i18n = useI18n();
  const [drawerOpen, setDrawerOpen] = useState(false);

  const instanceQuery = useWorkspaceTemplateInstancesQuery(workspaceId);
  const assignmentQuery = useTemplateAssignmentsQuery(workspaceId, {
    skip: 0,
    take: 500,
  });
  const catalogQuery = useTemplateCatalogQuery({
    skip: 0,
    take: 500,
  });

  const { instances } = instanceQuery;
  const { assignments } = assignmentQuery;
  const { entries: catalogEntries } = catalogQuery;

  const catalogById = useMemo(() => {
    const map = new Map<string, { title: string; kind: string }>();
    for (const entry of catalogEntries) {
      map.set(String(entry.id), {
        title: templateDisplayTitle(i18n, entry),
        kind: String(entry.kind ?? "page"),
      });
    }
    return map;
  }, [catalogEntries, i18n]);

  // Merge active policy assignments with materialized workspace template
  // instances so enabled catalog-only presentation and diagram templates
  // (which intentionally have no instance row) appear alongside document
  // templates, while disabled/archived policies are excluded from the active
  // workspace summary.
  const mergedTemplates = useMemo(() => {
    type InstanceRow = {
      id: string;
      templateId: string;
      revisionId: string;
      state: string;
      lastSyncedAt: string | null;
      lastErrorMessage: string | null;
    };
    const instanceByTemplate = new Map<string, InstanceRow>();
    for (const inst of instances as InstanceRow[]) {
      instanceByTemplate.set(String(inst.templateId), inst);
    }

    const coveredTemplateIds = new Set<string>();
    const rows: Array<{
      key: string;
      templateId: string;
      instance: InstanceRow | null;
    }> = [];

    for (const assignment of assignments as Array<{
      id: string;
      templateId: string;
      isEnabled?: boolean;
    }>) {
      const tid = String(assignment.templateId);
      coveredTemplateIds.add(tid);
      if (assignment.isEnabled === false) continue;
      rows.push({
        key: assignment.id,
        templateId: tid,
        instance: instanceByTemplate.get(tid) ?? null,
      });
    }

    for (const inst of instances as InstanceRow[]) {
      const tid = String(inst.templateId);
      if (String(inst.state ?? "").toLowerCase() === "retired") continue;
      if (!coveredTemplateIds.has(tid)) {
        rows.push({
          key: inst.id,
          templateId: tid,
          instance: inst,
        });
      }
    }

    return rows;
  }, [assignments, instances]);

  const queryError =
    assignmentQuery.error ?? instanceQuery.error ?? catalogQuery.error;
  const isInitialLoading =
    (assignmentQuery.isLoading && !assignmentQuery.data) ||
    (instanceQuery.isLoading && !instanceQuery.data) ||
    (catalogQuery.isLoading && !catalogQuery.data);

  return (
    <Stack>
      <Group justify="space-between">
        <Group>
          <SettingsSectionHeading level={3}>
            {i18n.t("admin.workspaces.panel.templates")}
          </SettingsSectionHeading>
          {!queryError && !isInitialLoading && (
            <Badge tone="neutral">{mergedTemplates.length}</Badge>
          )}
        </Group>
        <Button
          type="button"
          variant="secondary"
          onClick={() => setDrawerOpen(true)}
        >
          {i18n.t("admin.workspaces.panel.templates-manage")}
        </Button>
      </Group>
      <WorkspaceTemplateDrawer
        workspaceId={workspaceId}
        open={drawerOpen}
        onOpenChange={setDrawerOpen}
      />
      <Stack>
        {queryError ? (
          <SettingsNotice
            tone="error"
            title={i18n.t("com.myoxus.settings.common.load-error")}
          >
            <Stack>
              <span>
                {queryError instanceof Error
                  ? queryError.message
                  : String(queryError)}
              </span>
              <Group>
                <Button
                  type="button"
                  variant="secondary"
                  onClick={() => {
                    void assignmentQuery.mutate?.(undefined, {
                      throwOnError: false,
                    });
                    void instanceQuery.mutate?.(undefined, {
                      throwOnError: false,
                    });
                    void catalogQuery.mutate?.(undefined, {
                      throwOnError: false,
                    });
                  }}
                >
                  {i18n.t("admin.error.retry")}
                </Button>
              </Group>
            </Stack>
          </SettingsNotice>
        ) : isInitialLoading ? (
          <SettingsSkeleton
            aria-label={i18n.t("admin.workspaces.panel.templates-loading")}
          />
        ) : mergedTemplates.length === 0 ? (
          <SettingsEmptyState
            title={i18n.t("admin.workspaces.panel.templates-none")}
          />
        ) : (
          mergedTemplates.map(({ key, templateId, instance }) => {
            const catalogEntry = catalogById.get(templateId);
            const templateName = catalogEntry?.title ?? templateId;
            return (
              <SettingsToolbar key={key} justify="space-between">
                <SurfaceListItemMain grow>
                  <SettingsListItemTitle truncate>
                    {templateName}
                  </SettingsListItemTitle>
                  {instance && (
                    <SettingsStatusText>
                      <SettingsListItemMeta>
                        {String(instance.revisionId).slice(0, 8)}
                      </SettingsListItemMeta>
                      {instance.lastSyncedAt && (
                        <SettingsListItemMeta>
                          {i18n.t("admin.workspaces.panel.template-synced", {
                            date: formatAdminDate(
                              i18n.language,
                              instance.lastSyncedAt,
                            ),
                          })}
                        </SettingsListItemMeta>
                      )}
                    </SettingsStatusText>
                  )}
                  {instance?.lastErrorMessage && (
                    <SettingsStatusText tone="error">
                      {instance.lastErrorMessage}
                    </SettingsStatusText>
                  )}
                </SurfaceListItemMain>
                <Group>
                  {catalogEntry && isPresentationCatalogEntry(catalogEntry) && (
                    <TemplateKindBadge kind="presentation" />
                  )}
                  {catalogEntry && isDiagramCatalogEntry(catalogEntry) && (
                    <TemplateKindBadge kind="diagram" />
                  )}
                  {instance && (
                    <TemplateInstanceStateBadge
                      state={(instance.state ?? "Ok") as TemplateInstanceState}
                    />
                  )}
                </Group>
              </SettingsToolbar>
            );
          })
        )}
      </Stack>
    </Stack>
  );
}
