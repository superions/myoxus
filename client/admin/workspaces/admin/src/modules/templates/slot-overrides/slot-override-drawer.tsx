/**
 * Shared slide-over editor, system-default viewer, and strictly sandboxed live
 * preview drawer for Mail (`UT10-07`) and Standard HTML (`UT10-08`) sparse
 * template slot overrides.
 */
import { type TemplateSlotScope, TemplateSlotStatus } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  CheckIcon,
  CopyIcon,
  DownloadIcon,
  RefreshCwIcon,
  ResetIcon,
  UploadIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Box,
  Button,
  CopyButton,
  Drawer,
  FieldLabel,
  FileButton,
  Group,
  MonoText,
  notify,
  Paper,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsNotice,
  SettingsSkeleton,
  SettingsStatusText,
  SettingsStickyActionBar,
  Stack,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Textarea,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { AdminConfirmModal } from "../../../components/shared/admin-confirm-modal";
import {
  formatAdminBytes,
  formatAdminDateTime,
} from "../../../utils/locale-format";
import {
  downloadSlotContentFile,
  type TemplateSlotDiagnostic,
  useResetTemplateSlotOverrideMutation,
  useTemplateSlotContentQuery,
  useUpsertTemplateSlotOverrideMutation,
} from "./api";
import {
  buildSandboxedPreviewSrcDoc,
  slotDisplayTitle,
  slotFileAccept,
  slotGroupLabel,
  slotStatusBadgeTone,
  slotStatusLabel,
} from "./slot-metadata";

export interface SlotPreviewOutput {
  valid: boolean;
  error?: string | null;
  subject?: string | null;
  html?: string | null;
  text?: string | null;
  contentType?: string | null;
}

type DrawerTab = "edit" | "system" | "preview";

type PendingDiscardAction =
  | { type: "close" }
  | { type: "switch"; nextSlot: TemplateSlotDiagnostic };

export function SlotOverrideDrawer({
  scope,
  slot,
  onClose,
  onCancelSwitch,
  onMutated,
  onPreview,
  onSendTest,
}: {
  scope: TemplateSlotScope;
  slot: TemplateSlotDiagnostic | null;
  onClose: () => void;
  onCancelSwitch?: (keptSlotPath: string) => void;
  onMutated: () => void;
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
  const [activeSlot, setActiveSlot] = useState<TemplateSlotDiagnostic | null>(
    slot,
  );
  const [activeTab, setActiveTab] = useState<DrawerTab>("edit");
  const [draft, setDraft] = useState("");
  const [baseline, setBaseline] = useState("");
  const [loadedSlotPath, setLoadedSlotPath] = useState<string | null>(null);
  const [syncedSignature, setSyncedSignature] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [resetting, setResetting] = useState(false);
  const [sendingTest, setSendingTest] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [preview, setPreview] = useState<SlotPreviewOutput | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [pendingDiscard, setPendingDiscard] =
    useState<PendingDiscardAction | null>(null);
  const [resetConfirmOpen, setResetConfirmOpen] = useState(false);
  const previewSeqRef = useRef(0);
  const fileResetRef = useRef<() => void>(null);

  const slotPath = activeSlot?.slotPath ?? null;
  const contentQuery = useTemplateSlotContentQuery(scope, slotPath);
  const upsertMutation = useUpsertTemplateSlotOverrideMutation();
  const resetMutation = useResetTemplateSlotOverrideMutation();

  const serverContent =
    contentQuery.content && contentQuery.content.slotPath === slotPath
      ? contentQuery.content
      : null;

  const isDirty =
    loadedSlotPath !== null &&
    loadedSlotPath === slotPath &&
    draft !== baseline;

  const resetLocalStateForSlot = useCallback(
    (next: TemplateSlotDiagnostic | null) => {
      previewSeqRef.current += 1;
      setActiveSlot(next);
      setActiveTab("edit");
      setDraft("");
      setBaseline("");
      setLoadedSlotPath(null);
      setSyncedSignature(null);
      setSaveError(null);
      setPreview(null);
      setPreviewLoading(false);
      setPendingDiscard(null);
      setResetConfirmOpen(false);
    },
    [],
  );

  // Sync incoming `slot` prop while guarding unsaved edits on direct slot A -> slot B switches.
  useEffect(() => {
    const incomingPath = slot?.slotPath ?? null;
    const currentPath = activeSlot?.slotPath ?? null;
    if (incomingPath === currentPath) {
      if (slot && activeSlot && slot !== activeSlot) {
        setActiveSlot(slot);
      }
      return;
    }
    if (incomingPath === null) {
      resetLocalStateForSlot(null);
      return;
    }
    if (currentPath !== null && isDirty) {
      setPendingDiscard({ type: "switch", nextSlot: slot! });
      return;
    }
    resetLocalStateForSlot(slot);
  }, [activeSlot, isDirty, resetLocalStateForSlot, slot]);

  // Initialize or refresh draft from server content without clobbering unsaved local edits.
  const serverSignature = serverContent
    ? `${serverContent.slotPath}\0${serverContent.status}\0${serverContent.overrideContent ?? ""}\0${serverContent.effectiveContent}`
    : null;

  useEffect(() => {
    if (!serverContent || !serverSignature) return;
    const isNewSlot = loadedSlotPath !== serverContent.slotPath;
    if (!isNewSlot && (isDirty || syncedSignature === serverSignature)) {
      return;
    }
    const initial =
      serverContent.overrideContent ?? serverContent.effectiveContent;
    setDraft(initial);
    setBaseline(initial);
    setLoadedSlotPath(serverContent.slotPath);
    setSyncedSignature(serverSignature);
    setSaveError(null);
    if (isNewSlot || initial !== draft) {
      setPreview(null);
    }
  }, [draft, isDirty, loadedSlotPath, serverContent, serverSignature, syncedSignature]);

  const currentStatus =
    serverContent?.status ?? activeSlot?.status ?? TemplateSlotStatus.SYSTEM;
  const currentIncompatibilityReason =
    serverContent?.incompatibilityReason ??
    activeSlot?.incompatibilityReason ??
    null;
  const updatedAt = serverContent?.updatedAt ?? activeSlot?.updatedAt ?? null;
  const isInvalid = Boolean(saveError) || preview?.valid === false;

  const draftByteSize = useMemo(
    () => new TextEncoder().encode(draft).length,
    [draft],
  );

  // When a slot is INCOMPATIBLE, the editor holds the broken override even before
  // typing (`isDirty === false`). Pass `draft` explicitly so Preview and Test Mail
  // validate the editor's broken code instead of silently falling back to system default.
  const effectiveDraftForValidation = useMemo(
    () =>
      isDirty || currentStatus === TemplateSlotStatus.INCOMPATIBLE
        ? draft
        : null,
    [currentStatus, draft, isDirty],
  );

  const runPreview = useCallback(async () => {
    if (!slotPath) return;
    const seq = ++previewSeqRef.current;
    setPreviewLoading(true);
    try {
      const result = await onPreview(
        slotPath,
        effectiveDraftForValidation,
        activeSlot?.locale ?? i18n.language,
      );
      if (seq === previewSeqRef.current) {
        setPreview(result);
      }
    } catch (err) {
      if (seq === previewSeqRef.current) {
        setPreview({
          valid: false,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    } finally {
      if (seq === previewSeqRef.current) {
        setPreviewLoading(false);
      }
    }
  }, [
    activeSlot?.locale,
    effectiveDraftForValidation,
    i18n.language,
    onPreview,
    slotPath,
  ]);

  const handleTabChange = useCallback(
    (next: string) => {
      const tab = next as DrawerTab;
      setActiveTab(tab);
      if (tab === "preview") {
        void runPreview();
      }
    },
    [runPreview],
  );

  const requestClose = useCallback(() => {
    if (saving || resetting) return;
    if (isDirty) {
      setPendingDiscard({ type: "close" });
      return;
    }
    onClose();
  }, [isDirty, onClose, resetting, saving]);

  const updateDraft = useCallback((nextValue: string) => {
    setDraft(nextValue);
    setSaveError(null);
    setPreview(null);
  }, []);

  const handleLoadFile = useCallback(
    async (file: File | null) => {
      fileResetRef.current?.();
      if (!file) return;
      try {
        const text = await file.text();
        updateDraft(text);
      } catch (err) {
        setSaveError(err instanceof Error ? err.message : String(err));
      }
    },
    [updateDraft],
  );

  const handleSave = useCallback(async () => {
    if (!slotPath || saving || resetting || !isDirty || isInvalid) return;
    setSaving(true);
    setSaveError(null);
    try {
      const res = await upsertMutation.trigger({
        scope,
        slotPath,
        content: draft,
      });
      const updated = res.admin.upsertTemplateSlotOverride;
      setBaseline(draft);
      if (updated.status === TemplateSlotStatus.SYSTEM) {
        notify.success({
          title: i18n.t("admin.templates.slots.toast.saved-unchanged"),
        });
      } else {
        notify.success({
          title: i18n.t("admin.templates.slots.toast.saved"),
        });
      }
      await contentQuery.mutate();
      onMutated();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setSaveError(message);
      notify.error({
        title: i18n.t("admin.common.save-failed"),
        message,
      });
    } finally {
      setSaving(false);
    }
  }, [
    contentQuery,
    draft,
    i18n,
    isDirty,
    isInvalid,
    onMutated,
    resetting,
    saving,
    scope,
    slotPath,
    upsertMutation,
  ]);

  const handleReset = useCallback(async () => {
    if (!slotPath || resetting) return;
    setResetting(true);
    setSaveError(null);
    try {
      await resetMutation.trigger({ scope, slotPath });
      setResetConfirmOpen(false);
      notify.success({
        title: i18n.t("admin.templates.slots.toast.reset"),
      });
      const fresh = await contentQuery.mutate();
      const freshContent = fresh?.admin?.templateSlotContent;
      if (freshContent && freshContent.slotPath === slotPath) {
        const nextText =
          freshContent.overrideContent ?? freshContent.effectiveContent;
        setDraft(nextText);
        setBaseline(nextText);
        setSyncedSignature(
          `${freshContent.slotPath}\0${freshContent.status}\0${freshContent.overrideContent ?? ""}\0${freshContent.effectiveContent}`,
        );
      } else if (serverContent) {
        setDraft(serverContent.systemContent);
        setBaseline(serverContent.systemContent);
      }
      setPreview(null);
      onMutated();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setSaveError(message);
      notify.error({
        title: i18n.t("admin.common.save-failed"),
        message,
      });
    } finally {
      setResetting(false);
    }
  }, [
    contentQuery,
    i18n,
    onMutated,
    resetMutation,
    resetting,
    scope,
    serverContent,
    slotPath,
  ]);

  const handleSendTest = useCallback(async () => {
    if (!slotPath || !onSendTest || sendingTest) return;
    setSendingTest(true);
    try {
      await onSendTest(
        slotPath,
        effectiveDraftForValidation,
        activeSlot?.locale ?? i18n.language,
      );
      notify.success({
        title: i18n.t("admin.common.test-email-sent"),
        message: i18n.t("admin.common.test-email-sent-description"),
      });
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      notify.error({
        title: i18n.t("admin.common.test-email-failed"),
        message,
      });
    } finally {
      setSendingTest(false);
    }
  }, [
    activeSlot?.locale,
    effectiveDraftForValidation,
    i18n,
    onSendTest,
    sendingTest,
    slotPath,
  ]);

  const previewSrcDoc = useMemo(() => {
    if (!preview?.valid || !preview.html) return null;
    return buildSandboxedPreviewSrcDoc(preview.html, preview.contentType);
  }, [preview]);

  return (
    <>
      <Drawer
        open={activeSlot !== null}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) requestClose();
        }}
        title={activeSlot ? slotDisplayTitle(i18n, activeSlot.slotPath) : ""}
        description={
          activeSlot ? (
            <Group gap="xs" wrap="wrap" align="center">
              <MonoText>{activeSlot.slotPath}</MonoText>
              <Badge tone={slotStatusBadgeTone(currentStatus)}>
                {slotStatusLabel(i18n, currentStatus)}
              </Badge>
              {activeSlot.locale ? (
                <Badge tone="neutral">{activeSlot.locale.toUpperCase()}</Badge>
              ) : null}
              <Badge tone="neutral">
                {slotGroupLabel(i18n, activeSlot.group)}
              </Badge>
              {updatedAt ? (
                <SettingsStatusText>
                  {formatAdminDateTime(i18n.language, updatedAt)}
                </SettingsStatusText>
              ) : null}
            </Group>
          ) : null
        }
        size="min(56rem, 100vw)"
        data-testid="slot-override-drawer"
      >
        {activeSlot ? (
          <Stack>
            {currentStatus === TemplateSlotStatus.INCOMPATIBLE ? (
              <SettingsNotice
                tone="warning"
                title={i18n.t("admin.templates.status.incompatible")}
                data-testid="slot-override-incompatible-alert"
              >
                <Stack gap="xs">
                  <SettingsStatusText>
                    {i18n.t(
                      "admin.templates.slots.incompatible.banner-description",
                      { count: 1 },
                    )}
                  </SettingsStatusText>
                  {currentIncompatibilityReason ? (
                    <MonoText>{currentIncompatibilityReason}</MonoText>
                  ) : null}
                </Stack>
              </SettingsNotice>
            ) : null}

            {contentQuery.isLoading && !serverContent ? (
              <SettingsSkeleton />
            ) : contentQuery.error ? (
              <SettingsNotice tone="error">
                {contentQuery.error instanceof Error
                  ? contentQuery.error.message
                  : String(contentQuery.error)}
              </SettingsNotice>
            ) : serverContent ? (
              <Tabs
                value={activeTab}
                onValueChange={handleTabChange}
                layout="embedded"
                variant="pills"
              >
                <TabsList data-testid="slot-override-drawer-tabs">
                  <TabsTrigger value="edit" data-testid="slot-drawer-tab-edit">
                    {i18n.t("admin.actions.edit")}
                  </TabsTrigger>
                  <TabsTrigger
                    value="system"
                    data-testid="slot-drawer-tab-system"
                  >
                    {i18n.t("admin.templates.slots.drawer.tab.system")}
                  </TabsTrigger>
                  <TabsTrigger
                    value="preview"
                    data-testid="slot-drawer-tab-preview"
                  >
                    {i18n.t("admin.pdf-export.detail.tab.preview")}
                  </TabsTrigger>
                </TabsList>

                <TabsContent value="edit" layout="stack">
                  <Group justify="space-between" wrap="wrap" align="center">
                    <Group gap="xs" wrap="wrap">
                      <FileButton
                        resetRef={fileResetRef}
                        onChange={(file) => void handleLoadFile(file)}
                        accept={slotFileAccept(activeSlot.slotPath)}
                      >
                        {(props) => (
                          <Button
                            {...props}
                            variant="secondary"
                            disabled={saving || resetting}
                            prefix={<UploadIcon aria-hidden />}
                            data-testid="slot-override-load-file"
                          >
                            {i18n.t("admin.templates.slots.action.load-file")}
                          </Button>
                        )}
                      </FileButton>
                      <Button
                        variant="secondary"
                        disabled={
                          saving ||
                          resetting ||
                          draft === serverContent.systemContent
                        }
                        onClick={() => updateDraft(serverContent.systemContent)}
                        data-testid="slot-override-load-system"
                      >
                        {i18n.t(
                          "admin.templates.slots.action.load-system-default",
                        )}
                      </Button>
                    </Group>

                    <Group gap="xs" align="center">
                      {isDirty ? (
                        <Badge
                          tone="warning"
                          data-testid="slot-override-unsaved-badge"
                        >
                          {i18n.t("admin.state.unsaved-changes")}
                        </Badge>
                      ) : null}
                      <MonoText>
                        {formatAdminBytes(i18n.language, draftByteSize, {
                          fallback: "0 B",
                        })}
                      </MonoText>
                    </Group>
                  </Group>

                  {saveError ? (
                    <SettingsNotice
                      tone="error"
                      title={i18n.t("admin.templates.slots.preview.error-title")}
                      data-testid="slot-override-inline-error"
                    >
                      <MonoText>{saveError}</MonoText>
                    </SettingsNotice>
                  ) : null}

                  <Textarea
                    aria-label={i18n.t("admin.templates.slots.editor.aria")}
                    mono
                    rows={22}
                    disabled={saving || resetting}
                    value={draft}
                    onChange={updateDraft}
                    data-testid="slot-override-editor"
                  />
                </TabsContent>

                <TabsContent value="system" layout="stack">
                  <Group gap="xs" wrap="wrap">
                    <CopyButton value={serverContent.systemContent}>
                      {({ copied, copy }) => (
                        <Button
                          variant="secondary"
                          prefix={
                            copied ? (
                              <CheckIcon aria-hidden />
                            ) : (
                              <CopyIcon aria-hidden />
                            )
                          }
                          onClick={copy}
                          data-testid="slot-override-copy-system"
                        >
                          {copied
                            ? i18n.t("admin.actions.copied")
                            : i18n.t("admin.actions.copy")}
                        </Button>
                      )}
                    </CopyButton>
                    <Button
                      variant="secondary"
                      prefix={<DownloadIcon aria-hidden />}
                      onClick={() =>
                        downloadSlotContentFile(
                          activeSlot.slotPath,
                          serverContent.systemContent,
                        )
                      }
                      data-testid="slot-override-download-system"
                    >
                      {i18n.t("admin.templates.slots.action.download-file")}
                    </Button>
                  </Group>

                  <Textarea
                    aria-label={i18n.t(
                      "admin.templates.slots.drawer.tab.system",
                    )}
                    readOnly
                    mono
                    rows={22}
                    value={serverContent.systemContent}
                    data-testid="slot-override-system-readonly"
                  />
                </TabsContent>

                <TabsContent value="preview" layout="stack">
                  <Group justify="space-between" wrap="wrap" align="center">
                    <Group gap="xs" wrap="wrap">
                      <Button
                        variant="secondary"
                        prefix={<RefreshCwIcon aria-hidden />}
                        loading={previewLoading}
                        onClick={() => void runPreview()}
                        data-testid="slot-override-refresh-preview"
                      >
                        {i18n.t("admin.actions.refresh")}
                      </Button>
                      {onSendTest ? (
                        <Button
                          variant="secondary"
                          loading={sendingTest}
                          disabled={previewLoading || preview?.valid === false}
                          onClick={() => void handleSendTest()}
                          data-testid="slot-override-send-test-mail"
                        >
                          {i18n.t("admin.common.send-test-email")}
                        </Button>
                      ) : null}
                    </Group>
                    {isDirty ? (
                      <Badge tone="warning">
                        {i18n.t("admin.state.unsaved-changes")}
                      </Badge>
                    ) : null}
                  </Group>

                  {previewLoading ? (
                    <SettingsSkeleton />
                  ) : preview && !preview.valid ? (
                    <SettingsNotice
                      tone="error"
                      title={i18n.t("admin.templates.slots.preview.error-title")}
                      data-testid="slot-override-preview-error"
                    >
                      <MonoText>{preview.error ?? ""}</MonoText>
                    </SettingsNotice>
                  ) : preview?.valid ? (
                    <Stack>
                      {preview.subject ? (
                        <SettingsDefinitionList>
                          <SettingsDefinitionItem
                            label={i18n.t(
                              "admin.templates.slots.preview.subject",
                            )}
                          >
                            {preview.subject}
                          </SettingsDefinitionItem>
                        </SettingsDefinitionList>
                      ) : null}

                      {previewSrcDoc ? (
                        <Stack gap="xs">
                          <FieldLabel>
                            {i18n.t("admin.templates.slots.preview.html")}
                          </FieldLabel>
                          <Paper
                            withBorder
                            radius="sm"
                            p={0}
                            style={{ overflow: "hidden" }}
                          >
                            <Box
                              component="iframe"
                              sandbox=""
                              srcDoc={previewSrcDoc}
                              title={i18n.t(
                                "admin.templates.slots.preview.html",
                              )}
                              w="100%"
                              h="28rem"
                              style={{
                                border: 0,
                                display: "block",
                                background: "var(--mantine-color-white)",
                              }}
                              data-testid="slot-override-preview-frame"
                            />
                          </Paper>
                        </Stack>
                      ) : null}

                      {preview.text ? (
                        <Stack gap="xs">
                          <FieldLabel>
                            {i18n.t("admin.templates.slots.preview.plain-text")}
                          </FieldLabel>
                          <Textarea
                            readOnly
                            mono
                            rows={8}
                            value={preview.text}
                            data-testid="slot-override-preview-text"
                          />
                        </Stack>
                      ) : null}
                    </Stack>
                  ) : null}
                </TabsContent>
              </Tabs>
            ) : null}

            <SettingsStickyActionBar
              elevated
              status={
                currentStatus !== TemplateSlotStatus.SYSTEM ? (
                  <Button
                    variant="secondary"
                    prefix={<ResetIcon aria-hidden />}
                    disabled={saving || resetting}
                    onClick={() => setResetConfirmOpen(true)}
                    data-testid="slot-override-reset-button"
                  >
                    {i18n.t("admin.templates.slots.action.reset-slot")}
                  </Button>
                ) : undefined
              }
              data-testid="slot-override-sticky-footer"
            >
              <Button
                variant="secondary"
                disabled={saving || resetting}
                onClick={requestClose}
                data-testid="slot-override-cancel-button"
              >
                {i18n.t("admin.actions.cancel")}
              </Button>
              <Button
                variant="primary"
                loading={saving}
                disabled={
                  !isDirty || isInvalid || saving || resetting || !serverContent
                }
                onClick={() => void handleSave()}
                data-testid="slot-override-save-button"
              >
                {saving
                  ? i18n.t("admin.common.saving")
                  : i18n.t("admin.actions.save")}
              </Button>
            </SettingsStickyActionBar>
          </Stack>
        ) : null}
      </Drawer>

      <AdminConfirmModal
        open={pendingDiscard !== null}
        onOpenChange={(open) => {
          if (!open) {
            const pending = pendingDiscard;
            setPendingDiscard(null);
            if (pending?.type === "switch" && activeSlot) {
              onCancelSwitch?.(activeSlot.slotPath);
            }
          }
        }}
        title={i18n.t("admin.templates.slots.drawer.unsaved-title")}
        description={i18n.t("admin.templates.slots.drawer.unsaved-description", {
          slotPath: slotPath ?? "",
        })}
        confirmText={i18n.t("admin.actions.discard")}
        confirmButtonOptions={{ variant: "error" }}
        onConfirm={() => {
          const pending = pendingDiscard;
          setPendingDiscard(null);
          if (pending?.type === "switch") {
            resetLocalStateForSlot(pending.nextSlot);
          } else {
            resetLocalStateForSlot(null);
            onClose();
          }
        }}
      />

      <AdminConfirmModal
        open={resetConfirmOpen}
        onOpenChange={setResetConfirmOpen}
        title={i18n.t("admin.templates.slots.drawer.reset-confirm-title")}
        description={i18n.t(
          "admin.templates.slots.drawer.reset-confirm-description",
          { slotPath: slotPath ?? "" },
        )}
        confirmText={i18n.t("admin.templates.slots.action.reset-slot")}
        confirmButtonOptions={{ variant: "error", loading: resetting }}
        onConfirm={() => {
          void handleReset();
        }}
      />
    </>
  );
}
