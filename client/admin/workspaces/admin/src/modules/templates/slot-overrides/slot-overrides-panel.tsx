/**
 * Reusable inventory, filter toolbar, ZIP import/export, fail-safe warning
 * banner, and drawer host shared by `Admin → Vorlagen → E-Mail` (`UT10-07`)
 * and `Admin → Vorlagen → HTML-Seiten` (`UT10-08`).
 */
import {
  adminTemplateSlotContentQuery,
  type TemplateSlotScope,
  TemplateSlotStatus,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  DownloadIcon,
  MoreHorizontalIcon,
  PencilIcon,
  RefreshCwIcon,
  ResetIcon,
  UploadIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  EmptyState,
  FormSelect,
  Group,
  IconButton,
  InlineActionButton,
  Input,
  Menu,
  MenuItem,
  MenuSeparator,
  MonoText,
  notify,
  SettingsCollectionToolbar,
  SettingsDetailHeader,
  SettingsListItemMeta,
  SettingsListItemTitle,
  SettingsNotice,
  SettingsSkeleton,
  SettingsStatusText,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
} from "@myoxus/ui-facade";
import { type ReactNode, useCallback, useMemo, useState } from "react";

import { AdminConfirmModal } from "../../../components/shared/admin-confirm-modal";
import { useMutateQueryResource } from "../../../use-mutation";
import { formatAdminDateTime } from "../../../utils/locale-format";
import {
  downloadSlotContentFile,
  exportTemplateSlotsZip,
  fetchSlotContentOnce,
  type TemplateSlotDiagnostic,
  useResetAllTemplateSlotOverridesMutation,
  useResetTemplateSlotOverrideMutation,
  useTemplateSlotOverridesQuery,
} from "./api";
import { SlotImportZipDialog } from "./slot-import-zip-dialog";
import {
  slotDisplayTitle,
  slotGroupLabel,
  slotStatusBadgeTone,
  slotStatusLabel,
} from "./slot-metadata";
import {
  SlotOverrideDrawer,
  type SlotPreviewOutput,
} from "./slot-override-drawer";

type StatusFilter = "all" | TemplateSlotStatus;

export function SlotOverridesPanel({
  scope,
  title,
  description,
  introNotice,
  testIdPrefix,
  onPreview,
  onSendTest,
}: {
  scope: TemplateSlotScope;
  title: string;
  description: string;
  introNotice?: ReactNode;
  testIdPrefix: string;
  onPreview: (
    slotPath: string,
    draftContent: string | null,
    locale: string | null,
  ) => Promise<SlotPreviewOutput>;
  onSendTest?: (
    slotPath: string,
    draftContent: string | null,
    locale: string | null,
  ) => Promise<void>;
}) {
  const i18n = useI18n();
  const query = useTemplateSlotOverridesQuery(scope);
  const mutateQuery = useMutateQueryResource();
  const resetSingleMutation = useResetTemplateSlotOverrideMutation();
  const resetAllMutation = useResetAllTemplateSlotOverridesMutation();

  const [search, setSearch] = useState("");
  const [groupFilter, setGroupFilter] = useState("all");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [selectedSlotPath, setSelectedSlotPath] = useState<string | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [exportingVariant, setExportingVariant] = useState<
    "system" | "effective" | null
  >(null);
  const [resetTarget, setResetTarget] = useState<TemplateSlotDiagnostic | null>(
    null,
  );
  const [resettingSlot, setResettingSlot] = useState(false);
  const [resetAllOpen, setResetAllOpen] = useState(false);
  const [resettingAll, setResettingAll] = useState(false);

  const slots = query.slots;

  const selectedSlot = useMemo(
    () => slots.find((slot) => slot.slotPath === selectedSlotPath) ?? null,
    [selectedSlotPath, slots],
  );

  const incompatibleSlots = useMemo(
    () =>
      slots.filter(
        (slot) => slot.status === TemplateSlotStatus.INCOMPATIBLE,
      ),
    [slots],
  );

  const activeOverrideCount = useMemo(
    () =>
      slots.filter((slot) => slot.status !== TemplateSlotStatus.SYSTEM).length,
    [slots],
  );

  const groupFilterOptions = useMemo(() => {
    const locales = new Set<string>();
    const nonLocaleGroups = new Set<string>();
    for (const slot of slots) {
      if (slot.locale) {
        locales.add(slot.locale);
      } else {
        nonLocaleGroups.add(slot.group);
      }
    }
    const opts: Array<{ value: string; label: string }> = [
      {
        value: "all",
        label: i18n.t("admin.templates.slots.filter.all-groups"),
      },
    ];
    for (const group of Array.from(nonLocaleGroups).sort()) {
      opts.push({
        value: `group:${group}`,
        label: slotGroupLabel(i18n, group),
      });
    }
    for (const locale of Array.from(locales).sort()) {
      opts.push({
        value: `locale:${locale}`,
        label: locale.toUpperCase(),
      });
    }
    return opts;
  }, [i18n, slots]);

  const statusFilterOptions = useMemo(
    () => [
      {
        value: "all",
        label: i18n.t("admin.pdf-export.filter.status.all"),
      },
      {
        value: TemplateSlotStatus.SYSTEM,
        label: i18n.t("admin.pdf-export.source.system"),
      },
      {
        value: TemplateSlotStatus.OVERRIDDEN,
        label: i18n.t("admin.templates.slots.status.overridden"),
      },
      {
        value: TemplateSlotStatus.INCOMPATIBLE,
        label: i18n.t("admin.templates.status.incompatible"),
      },
    ],
    [i18n],
  );

  const filteredSlots = useMemo(() => {
    const needle = search.trim().toLocaleLowerCase();
    return slots.filter((slot) => {
      if (statusFilter !== "all" && slot.status !== statusFilter) return false;
      if (groupFilter.startsWith("locale:")) {
        const expected = groupFilter.slice("locale:".length);
        if (slot.locale !== expected) return false;
      } else if (groupFilter.startsWith("group:")) {
        const expected = groupFilter.slice("group:".length);
        if (slot.group !== expected) return false;
      }
      if (!needle) return true;
      const haystack = [
        slot.slotPath,
        slotDisplayTitle(i18n, slot.slotPath),
        slotGroupLabel(i18n, slot.group),
        slot.locale ?? "",
      ]
        .join(" ")
        .toLocaleLowerCase();
      return haystack.includes(needle);
    });
  }, [groupFilter, i18n, search, slots, statusFilter]);

  const hasActiveFilters =
    search.trim() !== "" || groupFilter !== "all" || statusFilter !== "all";

  const invalidateSlotContentCache = useCallback(
    (slotPath?: string) =>
      mutateQuery(
        adminTemplateSlotContentQuery,
        (vars) =>
          vars?.scope === scope && (!slotPath || vars?.slotPath === slotPath),
        { clearCachedData: true },
      ),
    [mutateQuery, scope],
  );

  const handleRefresh = useCallback(() => {
    void query.mutate();
  }, [query]);

  const handleImported = useCallback(() => {
    void invalidateSlotContentCache();
    void query.mutate();
  }, [invalidateSlotContentCache, query]);

  const handleExportZip = useCallback(
    async (variant: "system" | "effective") => {
      if (exportingVariant) return;
      setExportingVariant(variant);
      try {
        await exportTemplateSlotsZip(scope, variant, i18n);
      } finally {
        setExportingVariant(null);
      }
    },
    [exportingVariant, i18n, scope],
  );

  const handleDownloadSlotFile = useCallback(
    async (slot: TemplateSlotDiagnostic) => {
      try {
        const bundle = await fetchSlotContentOnce(scope, slot.slotPath);
        downloadSlotContentFile(slot.slotPath, bundle.effectiveContent);
      } catch (err) {
        notify.error({
          title: i18n.t("admin.templates.slots.toast.export-failed"),
          message: err instanceof Error ? err.message : String(err),
        });
      }
    },
    [i18n, scope],
  );

  const handleResetSingle = useCallback(async () => {
    if (!resetTarget || resettingSlot) return;
    setResettingSlot(true);
    try {
      const path = resetTarget.slotPath;
      await resetSingleMutation.trigger({
        scope,
        slotPath: path,
      });
      setResetTarget(null);
      notify.success({ title: i18n.t("admin.templates.slots.toast.reset") });
      await Promise.all([invalidateSlotContentCache(path), query.mutate()]);
    } catch (err) {
      notify.error({
        title: i18n.t("admin.common.save-failed"),
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setResettingSlot(false);
    }
  }, [
    i18n,
    invalidateSlotContentCache,
    query,
    resetSingleMutation,
    resetTarget,
    resettingSlot,
    scope,
  ]);

  const handleResetAll = useCallback(async () => {
    if (resettingAll) return;
    setResettingAll(true);
    try {
      await resetAllMutation.trigger({ scope });
      setResetAllOpen(false);
      notify.success({
        title: i18n.t("admin.templates.slots.toast.reset-all"),
      });
      await Promise.all([invalidateSlotContentCache(), query.mutate()]);
    } catch (err) {
      notify.error({
        title: i18n.t("admin.common.save-failed"),
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setResettingAll(false);
    }
  }, [
    i18n,
    invalidateSlotContentCache,
    query,
    resetAllMutation,
    resettingAll,
    scope,
  ]);

  return (
    <>
      <Stack component="section" data-testid={`${testIdPrefix}-panel`}>
        <SettingsDetailHeader
          title={title}
          description={description}
          headingLevel={2}
          divider={false}
          actions={
            <Group gap="xs" wrap="wrap">
              {activeOverrideCount > 0 ? (
                <Button
                  variant="secondary"
                  prefix={<ResetIcon aria-hidden />}
                  onClick={() => setResetAllOpen(true)}
                  data-testid={`${testIdPrefix}-reset-all`}
                >
                  {i18n.t("admin.templates.slots.action.reset-all")}
                </Button>
              ) : null}
              <Menu
                items={
                  <>
                    <MenuItem
                      prefixIcon={<DownloadIcon aria-hidden />}
                      disabled={exportingVariant !== null}
                      onSelect={() => void handleExportZip("effective")}
                      data-testid={`${testIdPrefix}-export-effective`}
                    >
                      {i18n.t("admin.templates.slots.action.export-effective")}
                    </MenuItem>
                    <MenuItem
                      prefixIcon={<DownloadIcon aria-hidden />}
                      disabled={exportingVariant !== null}
                      onSelect={() => void handleExportZip("system")}
                      data-testid={`${testIdPrefix}-export-system`}
                    >
                      {i18n.t("admin.templates.slots.action.export-system")}
                    </MenuItem>
                  </>
                }
              >
                <Button
                  variant="secondary"
                  prefix={<DownloadIcon aria-hidden />}
                  loading={exportingVariant !== null}
                  data-testid={`${testIdPrefix}-export-menu`}
                >
                  {i18n.t("admin.pdf-export.action.export-zip")}
                </Button>
              </Menu>
              <Button
                variant="secondary"
                prefix={<UploadIcon aria-hidden />}
                onClick={() => setImportOpen(true)}
                data-testid={`${testIdPrefix}-import-zip`}
              >
                {i18n.t("admin.templates.slots.action.import-zip")}
              </Button>
            </Group>
          }
        />

        {introNotice}

        {incompatibleSlots.length > 0 ? (
          <SettingsNotice
            tone="warning"
            title={i18n.t("admin.templates.slots.incompatible.banner-title")}
            data-testid={`${testIdPrefix}-incompatible-banner`}
          >
            <Stack gap="xs">
              <SettingsStatusText>
                {i18n.t(
                  "admin.templates.slots.incompatible.banner-description",
                  { count: incompatibleSlots.length },
                )}
              </SettingsStatusText>
              <Group gap="xs" wrap="wrap">
                {incompatibleSlots.map((broken) => (
                  <InlineActionButton
                    key={broken.slotPath}
                    onClick={() => setSelectedSlotPath(broken.slotPath)}
                  >
                    <MonoText>{broken.slotPath}</MonoText>
                  </InlineActionButton>
                ))}
              </Group>
            </Stack>
          </SettingsNotice>
        ) : null}

        <SettingsCollectionToolbar
          search={
            <Input
              value={search}
              onChange={setSearch}
              placeholder={i18n.t(
                "admin.templates.slots.filter.search-placeholder",
              )}
              aria-label={i18n.t(
                "admin.templates.slots.filter.search-placeholder",
              )}
              data-testid={`${testIdPrefix}-search`}
            />
          }
          filters={
            <>
              <FormSelect
                value={groupFilter}
                onChange={(value) => setGroupFilter(value ?? "all")}
                data={groupFilterOptions}
                allowDeselect={false}
                aria-label={i18n.t("admin.templates.slots.column.group")}
                data-testid={`${testIdPrefix}-group-filter`}
              />
              <FormSelect
                value={statusFilter}
                onChange={(value) =>
                  setStatusFilter((value ?? "all") as StatusFilter)
                }
                data={statusFilterOptions}
                allowDeselect={false}
                aria-label={i18n.t("admin.common.status")}
                data-testid={`${testIdPrefix}-status-filter`}
              />
            </>
          }
          actions={
            <>
              <IconButton
                variant="plain"
                size="default"
                onClick={handleRefresh}
                aria-label={i18n.t("admin.actions.refresh")}
                title={i18n.t("admin.actions.refresh")}
                data-testid={`${testIdPrefix}-refresh`}
              >
                <RefreshCwIcon aria-hidden />
              </IconButton>
              {hasActiveFilters ? (
                <Button
                  variant="plain"
                  onClick={() => {
                    setSearch("");
                    setGroupFilter("all");
                    setStatusFilter("all");
                  }}
                >
                  {i18n.t("admin.pdf-export.filter.reset")}
                </Button>
              ) : null}
            </>
          }
        />

        {query.isLoading && slots.length === 0 ? (
          <SettingsSkeleton />
        ) : query.error ? (
          <SettingsNotice tone="error">
            {query.error instanceof Error
              ? query.error.message
              : String(query.error)}
          </SettingsNotice>
        ) : filteredSlots.length === 0 ? (
          <EmptyState
            title={i18n.t("admin.templates.slots.empty")}
            cta={
              hasActiveFilters ? (
                <Button
                  variant="secondary"
                  onClick={() => {
                    setSearch("");
                    setGroupFilter("all");
                    setStatusFilter("all");
                  }}
                >
                  {i18n.t("admin.pdf-export.filter.reset")}
                </Button>
              ) : undefined
            }
          />
        ) : (
          <TableScrollContainer>
            <Table aria-label={title} data-testid={`${testIdPrefix}-table`}>
              <TableHeader>
                <TableRow>
                  <TableHead>
                    {i18n.t("admin.templates.slots.column.slot")}
                  </TableHead>
                  <TableHead>
                    {i18n.t("admin.templates.slots.column.group")}
                  </TableHead>
                  <TableHead>{i18n.t("admin.common.status")}</TableHead>
                  <TableHead>
                    {i18n.t("admin.templates.detail.field.updated")}
                  </TableHead>
                  <TableHead>{i18n.t("admin.common.actions")}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {filteredSlots.map((slot) => (
                  <TableRow
                    key={slot.slotPath}
                    data-testid={`${testIdPrefix}-row-${slot.slotPath}`}
                  >
                    <TableCell>
                      <Stack gap="xs">
                        <SettingsListItemTitle>
                          <InlineActionButton
                            onClick={() => setSelectedSlotPath(slot.slotPath)}
                            data-testid={`${testIdPrefix}-open-${slot.slotPath}`}
                          >
                            {slotDisplayTitle(i18n, slot.slotPath)}
                          </InlineActionButton>
                        </SettingsListItemTitle>
                        <SettingsListItemMeta>
                          <MonoText>{slot.slotPath}</MonoText>
                        </SettingsListItemMeta>
                      </Stack>
                    </TableCell>
                    <TableCell>
                      <Group gap="xs" wrap="wrap">
                        {slot.locale ? (
                          <Badge tone="neutral">
                            {slot.locale.toUpperCase()}
                          </Badge>
                        ) : null}
                        <Badge tone="neutral">
                          {slotGroupLabel(i18n, slot.group)}
                        </Badge>
                      </Group>
                    </TableCell>
                    <TableCell>
                      <Badge
                        tone={slotStatusBadgeTone(slot.status)}
                        data-testid={`${testIdPrefix}-status-${slot.slotPath}`}
                      >
                        {slotStatusLabel(i18n, slot.status)}
                      </Badge>
                    </TableCell>
                    <TableCell muted>
                      {slot.updatedAt
                        ? formatAdminDateTime(i18n.language, slot.updatedAt)
                        : "—"}
                    </TableCell>
                    <TableCell>
                      <Menu
                        items={
                          <>
                            <MenuItem
                              prefixIcon={<PencilIcon aria-hidden />}
                              onSelect={() =>
                                setSelectedSlotPath(slot.slotPath)
                              }
                            >
                              {i18n.t("admin.actions.edit")}
                            </MenuItem>
                            <MenuItem
                              prefixIcon={<DownloadIcon aria-hidden />}
                              onSelect={() => void handleDownloadSlotFile(slot)}
                            >
                              {i18n.t(
                                "admin.templates.slots.action.download-file",
                              )}
                            </MenuItem>
                            {slot.status !== TemplateSlotStatus.SYSTEM ? (
                              <>
                                <MenuSeparator />
                                <MenuItem
                                  prefixIcon={<ResetIcon aria-hidden />}
                                  type="danger"
                                  onSelect={() => setResetTarget(slot)}
                                >
                                  {i18n.t(
                                    "admin.templates.slots.action.reset-slot",
                                  )}
                                </MenuItem>
                              </>
                            ) : null}
                          </>
                        }
                      >
                        <IconButton
                          variant="plain"
                          size="default"
                          aria-label={i18n.t("admin.common.open-menu")}
                          data-testid={`${testIdPrefix}-menu-${slot.slotPath}`}
                        >
                          <MoreHorizontalIcon aria-hidden />
                        </IconButton>
                      </Menu>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </TableScrollContainer>
        )}
      </Stack>

      <SlotOverrideDrawer
        scope={scope}
        slot={selectedSlot}
        onClose={() => setSelectedSlotPath(null)}
        onCancelSwitch={(keptPath) => setSelectedSlotPath(keptPath)}
        onMutated={handleRefresh}
        onPreview={onPreview}
        onSendTest={onSendTest}
      />

      <SlotImportZipDialog
        scope={scope}
        open={importOpen}
        onClose={() => setImportOpen(false)}
        onImported={handleImported}
      />

      <AdminConfirmModal
        open={resetTarget !== null}
        onOpenChange={(open) => {
          if (!open) setResetTarget(null);
        }}
        title={i18n.t("admin.templates.slots.drawer.reset-confirm-title")}
        description={i18n.t(
          "admin.templates.slots.drawer.reset-confirm-description",
          { slotPath: resetTarget?.slotPath ?? "" },
        )}
        confirmText={i18n.t("admin.templates.slots.action.reset-slot")}
        confirmButtonOptions={{ variant: "error", loading: resettingSlot }}
        onConfirm={() => {
          void handleResetSingle();
        }}
      />

      <AdminConfirmModal
        open={resetAllOpen}
        onOpenChange={setResetAllOpen}
        title={i18n.t("admin.templates.slots.reset-all.confirm-title")}
        description={i18n.t(
          "admin.templates.slots.reset-all.confirm-description",
          { count: activeOverrideCount },
        )}
        confirmText={i18n.t("admin.templates.slots.action.reset-all")}
        confirmButtonOptions={{ variant: "error", loading: resettingAll }}
        onConfirm={() => {
          void handleResetAll();
        }}
      />
    </>
  );
}
