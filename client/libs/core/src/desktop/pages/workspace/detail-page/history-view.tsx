// SPDX-License-Identifier: AGPL-3.0-or-later
import { EmptyHistoryShape } from "@myoxus/core/components/myoxus/page-history-modal/empty-history-shape";
import { useDocumentViewContext } from "@myoxus/core/components/hooks/use-document-view-context";
import { useRegionalFormatters } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { PureEditorModeSwitch } from "@myoxus/core/editor/virgultum/mode-switch";
import { DocService } from "@myoxus/core/modules/doc";
import { GraphQLService } from "@myoxus/core/modules/server";
import { DocumentHistoryCaptureDialog } from "@myoxus/core/modules/doc-versioning/capture-dialog";
import {
  useDocumentHistory,
  useDocumentVersioningOverview,
  sortNamedDocumentVersions,
} from "@myoxus/core/modules/doc-versioning/history-data";
import { useHistorySelection } from "@myoxus/core/modules/doc-versioning/history-selection";
import type {
  HistoryRestoreTarget,
  PreparedHistoryRestore,
} from "@myoxus/core/modules/doc-versioning/restore-action";
import {
  type DocumentVersion,
  nameDocumentHistoryStateMutation,
  pinDocumentVersionMutation,
  unpinDocumentVersionMutation,
  updateDocumentVersionMutation,
} from "@myoxus/core/modules/doc-versioning/types";
import { DocumentVersionNameModal } from "@myoxus/core/modules/doc-versioning/version-name-modal";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { useHistoryManager } from "@myoxus/core/modules/doc-versioning/history-manager";
import { useHistoryNavigation } from "@myoxus/core/modules/doc-versioning/history-navigation";
import { HistoryPreviewContent } from "@myoxus/core/modules/doc-versioning/history-preview-content";
import { HistoryTimeline } from "@myoxus/core/modules/doc-versioning/history-timeline";
import { DocumentVersionDiffViewer } from "@myoxus/core/modules/doc-versioning/diff-viewer";
import { formatAutomaticCaptureSummary } from "@myoxus/core/modules/doc-versioning/versions-sidebar";
import { EditorService } from "@myoxus/core/modules/editor";
import {
  useIsActiveView,
  ViewBody,
  ViewHeader,
  ViewTitle,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { SettingsIcon } from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  Button,
  ConfirmModal,
  FormSelect,
  EmptyState,
  Grid,
  Group,
  IconButton,
  Loading,
  ModalStack,
  notify,
  MyoxusSegmentedControl,
  MyoxusText,
  Scrollable,
  SettingsNotice,
  Stack,
  WorkbenchHeaderContextPath,
  WorkbenchHeaderFrame,
} from "@myoxus/ui-facade";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

/** A document subview inside the existing RouteContainer shell, never a second editor host. */
export function HistoryView() {
  const doc = useService(DocService).doc;
  const workspace = useService(WorkspaceService).workspace;
  const navigation = useHistoryNavigation();
  const active = useIsActiveView();
  const t = useI18n();
  const { formatDateTime } = useRegionalFormatters();
  const title = t.t(
    useLiveData(useService(DocDisplayMetaService).title$(doc.id)),
  );
  const editorMode = useLiveData(useService(EditorService).editor.mode$);
  const trash = useLiveData(doc.meta$.map((meta) => meta.trash));
  useDocumentViewContext({
    active,
    docId: doc.id,
    editorContainer: null,
    isInTrash: trash,
    mode: editorMode,
  });
  const model = useHistoryManager({
    docCollection: workspace.docCollection,
    pageId: doc.id,
    onClose: navigation.close,
    controlledSelection: navigation.state.selection,
    onSelectionChange: navigation.select,
    invalidSelection: navigation.state.invalid,
    visible: active,
  });
  // ViewHeader is an island: its node mounts after this component's effects.
  const back = useCallback(
    (node: HTMLButtonElement | null) => {
      if (active) node?.focus();
    },
    [active],
  );
  const settings = model.overview?.workspaceHistorySettings;
  const unavailable =
    navigation.state.invalid || model.selectionState.unavailable;
  const failed =
    model.historyState.error ||
    model.namedState.error ||
    model.selectionState.error;
  const hasCanvas =
    !!model.snapshotPage?.getBlocksByFlavour("myoxus:surface").length;
  const hasCalcTables =
    !!model.snapshotPage?.getBlocksByFlavour("myoxus:calc-table").length;
  const previewMode = hasCanvas ? model.mode : "page";
  const canCapture = model.canUpdate && !trash;
  return (
    <>
      <ViewTitle title={title} />
      <ViewHeader>
        <WorkbenchHeaderFrame
          title={
            <WorkbenchHeaderContextPath
              current={title}
              parents={[t["com.myoxus.history.version-history"]()]}
            />
          }
          right={
            <Group>
              <Button
                ref={model.captureTrigger}
                data-testid="history-save-current-state"
                disabled={!canCapture}
                onClick={model.openCapture}
              >
                {t["com.myoxus.sidebar.document-versions.action.save-state"]()}
              </Button>
              {model.canManageWorkspaceSettings ? (
                <IconButton
                  data-testid="history-automation-settings"
                  icon={<SettingsIcon />}
                  tooltip={t["com.myoxus.history.action.automation-settings"]()}
                  onClick={model.openAutomationSettings}
                />
              ) : null}
              <Button
                ref={back}
                data-testid="history-back-to-document"
                onClick={navigation.close}
              >
                {t["com.myoxus.history.back-to-page"]()}
              </Button>
            </Group>
          }
        />
      </ViewHeader>
      <ViewBody>
        {/* Scope Grid alignment rather than inheriting the outer shell's flex-start.
            Flex growth provides a definite timeline/canvas viewport without fixed sizes. */}
        <Grid
          data-testid="document-history-view"
          align="stretch"
          display="flex"
          flex="1 1 auto"
          w="100%"
          styles={{ root: { flexDirection: "column" }, inner: { flex: 1 } }}
        >
          <Grid.Col span={4} display="flex" mih={0}>
            <Stack flex="1 1 0" mih={0}>
              {settings ? (
                <SettingsNotice>
                  {settings.runtimeAvailable
                    ? formatAutomaticCaptureSummary(
                        t,
                        settings.effectiveEditCaptureIntervalMs,
                        settings.effectiveEditCaptureEnabled,
                      )
                    : t[
                        "com.myoxus.settings.workspace.documents.history.notice.pending"
                      ]()}
                  {settings.lastEditCaptureAt ? (
                    <MyoxusText component="p" tone="secondary">
                      {t["com.myoxus.history.workspace-last-automatic-capture"](
                        { date: formatDateTime(settings.lastEditCaptureAt) },
                      )}
                    </MyoxusText>
                  ) : null}
                </SettingsNotice>
              ) : null}
              {model.historyState.loading && !model.historyList.length ? (
                <Loading />
              ) : (
                <HistoryTimeline
                  historyList={model.historyList}
                  namedVersions={model.namedVersions}
                  selection={model.selection}
                  onSelectionChange={model.selectVersion}
                  namedOnly={model.namedOnly}
                  onNamedOnlyChange={model.setNamedOnly}
                  loadingMore={model.loadingMore}
                  onLoadMore={model.loadMore}
                  canName={canCapture}
                  onName={model.openName}
                  onEdit={model.openEdit}
                  onTogglePin={(version) => void model.togglePin(version)}
                  versionActionBusy={model.versionActionBusy}
                />
              )}
            </Stack>
          </Grid.Col>
          <Grid.Col span={8} display="flex" mih={0}>
            <Stack
              flex="1 1 0"
              mih={0}
              miw={0}
              data-myoxus-ui-role="page-history-preview-shell"
            >
              {failed || unavailable ? (
                <SettingsNotice tone="error" data-testid="history-unavailable">
                  {t[
                    "com.myoxus.sidebar.document-versions.error.load-failed"
                  ]()}
                  {!navigation.state.invalid ? (
                    <Button onClick={model.retry}>{t["Retry"]()}</Button>
                  ) : null}
                </SettingsNotice>
              ) : null}
              {!model.canUpdate ? (
                <SettingsNotice>
                  {t["com.myoxus.history.update-denied"]()}
                </SettingsNotice>
              ) : null}
              {model.restoreError ? (
                <SettingsNotice tone="error">
                  {model.restoreError}
                </SettingsNotice>
              ) : null}
              {model.versionActionError ? (
                <SettingsNotice tone="error">
                  {model.versionActionError}
                </SettingsNotice>
              ) : null}
              {model.activeVersion ? (
                <>
                  <Stack
                    component="header"
                    data-myoxus-ui-role="page-history-preview-header"
                    data-capture-time={model.selectedTimestamp}
                  >
                    <Group justify="space-between">
                      <MyoxusText data-myoxus-ui-role="page-history-preview-title">
                        {model.selectedVersion?.label ?? model.title}
                      </MyoxusText>
                      {model.selectedTimestamp ? (
                        <MyoxusText
                          data-myoxus-ui-role="page-history-preview-timestamp"
                          tone="secondary"
                        >
                          {formatDateTime(model.selectedTimestamp)}
                        </MyoxusText>
                      ) : null}
                      <Button
                        ref={model.restoreTrigger}
                        data-testid="history-restore-selected"
                        disabled={model.isMutating || !model.restoreAvailable}
                        onClick={() => void model.onConfirmRestore()}
                      >
                        {t[
                          "com.myoxus.sidebar.document-versions.action.restore"
                        ]()}
                      </Button>
                    </Group>
                    <FormSelect
                      label={t["com.myoxus.sidebar.document-versions.title"]()}
                      placeholder={t["Snapshot"]()}
                      data-testid="history-named-version-select"
                      searchable
                      clearable
                      clearButtonProps={{
                        "aria-label": t["com.myoxus.common.clear-selection"](),
                        "aria-hidden": false,
                        tabIndex: 0,
                      }}
                      value={model.selection?.versionId ?? null}
                      data={model.namedVersions.map((version) => ({
                        value: version.id,
                        label: version.label,
                      }))}
                      onClear={() => {
                        if (model.selection)
                          model.selectVersion({
                            snapshotId: model.selection.snapshotId,
                          });
                      }}
                      onChange={(id) => {
                        const version = model.namedVersions.find(
                          (version) => version.id === id,
                        );
                        if (version)
                          model.selectVersion({
                            snapshotId: version.docHistoryId,
                            versionId: version.id,
                          });
                      }}
                    />
                    <MyoxusSegmentedControl
                      layout="fluid"
                      aria-label={t["com.myoxus.history.version-history"]()}
                      data={[
                        {
                          value: "preview",
                          label: t["com.myoxus.history.mode.preview"](),
                          testId: "history-mode-preview",
                        },
                        {
                          value: "changes",
                          label: t["com.myoxus.history.mode.changes"](),
                          testId: "history-mode-changes",
                        },
                      ]}
                      value={navigation.state.mode}
                      onChange={(value) =>
                        navigation.setMode(
                          value === "changes" ? "changes" : "preview",
                        )
                      }
                    />
                    {navigation.state.mode === "preview" ? (
                      <PureEditorModeSwitch
                        mode={previewMode}
                        setMode={model.setMode}
                        hideEdgeless={!hasCanvas}
                      />
                    ) : null}
                    {navigation.state.mode === "preview" && hasCalcTables ? (
                      <SettingsNotice data-testid="history-calc-table-notice">
                        {t["com.myoxus.history.calc-table-notice"]()}
                      </SettingsNotice>
                    ) : null}
                  </Stack>
                  {unavailable || model.selectionState.error ? null : model
                      .snapshotState.error ? (
                    <HistoryPreviewContent
                      mode={previewMode}
                      error={model.snapshotState.error}
                      onRetry={() => void model.snapshotState.retry()}
                    />
                  ) : model.snapshotState.isLoading ? (
                    <Loading />
                  ) : navigation.state.mode === "changes" ? (
                    model.selectedTimestamp ? (
                      <Scrollable.Root flex="1 1 auto" minHeight={0}>
                        <Scrollable.Viewport fill>
                          <DocumentVersionDiffViewer
                            visible={active}
                            workspace={workspace}
                            docId={model.pageDocId}
                            snapshotId={model.activeVersion}
                            captureTime={model.selectedTimestamp}
                            label={model.selectedVersion?.label}
                            graphqlService={model.graphQLService}
                          />
                        </Scrollable.Viewport>
                        <Scrollable.Scrollbar />
                      </Scrollable.Root>
                    ) : (
                      <Loading />
                    )
                  ) : (
                    <HistoryPreviewContent
                      page={model.snapshotPage}
                      mode={previewMode}
                      history={{
                        pageId: model.pageDocId,
                        historyId: model.activeVersion,
                      }}
                      error={model.snapshotState.error}
                      onRetry={() => void model.snapshotState.retry()}
                    />
                  )}
                </>
              ) : unavailable || failed ? null : model.namedVersionsLoading ||
                model.historyState.loading ? (
                <Loading />
              ) : (
                <EmptyState
                  data-testid="empty-history-prompt"
                  media={<EmptyHistoryShape />}
                  title={t["com.myoxus.history.empty-prompt.title"]()}
                  description={t[
                    "com.myoxus.history.empty-prompt.description"
                  ]()}
                />
              )}
            </Stack>
          </Grid.Col>
        </Grid>
      </ViewBody>
      {model.dialogs}
    </>
  );
}

export interface DocumentSnapshotHistoryRenderContext {
  snapshotId: string;
  metadata: NonNullable<ReturnType<typeof useHistorySelection>["metadata"]>;
  selectedVersion: DocumentVersion | undefined;
  timestamp: string | undefined;
}

export interface DocumentSnapshotHistoryViewProps {
  pageId: string;
  children: (
    id: string,
    context: DocumentSnapshotHistoryRenderContext,
  ) => ReactNode;
  canName?: boolean;
  canCapture?: boolean;
  beforeCapture?: () => Promise<void>;
  docTitle?: string;
  enableDiff?: boolean;
  onRestore?: (
    target: HistoryRestoreTarget,
    context: DocumentSnapshotHistoryRenderContext,
    prepared?: PreparedHistoryRestore,
  ) => Promise<{
    refreshError?: unknown;
    retryRefresh?: () => Promise<unknown>;
  } | void> | void;
  onRefreshRestored?: () => Promise<unknown>;
  prepareRestore?: (
    target: HistoryRestoreTarget,
    context: DocumentSnapshotHistoryRenderContext,
  ) => Promise<PreparedHistoryRestore | null | undefined>;
  canRestore?: boolean;
  isRestoring?: boolean;
  restoreError?: string | null;
  onRestored?: () => void;
}

/** Snapshot-backed history view reusable outside Virgultum Page/Editor scopes.
 * Preserves read-only Workbook preview defaults when optional mutation/diff props are omitted. */
export function DocumentSnapshotHistoryView({
  pageId,
  children,
  canName = false,
  canCapture = false,
  beforeCapture,
  docTitle,
  enableDiff = false,
  onRestore,
  prepareRestore,
  canRestore = true,
  isRestoring = false,
  restoreError: externalRestoreError = null,
  onRestored,
  onRefreshRestored,
}: DocumentSnapshotHistoryViewProps) {
  const t = useI18n();
  const { formatDateTime } = useRegionalFormatters();
  const navigation = useHistoryNavigation();
  const workspace = useService(WorkspaceService).workspace;
  const workspaceId = workspace.id;
  const graphQLService = useService(GraphQLService);
  const metadataCache = useServiceOptional(DocumentMetadataCacheService);
  const active = useIsActiveView();
  const [namedOnly, setNamedOnly] = useState(false);

  const preparationGeneration = useRef(0);
  const restoreTrigger = useRef<HTMLButtonElement | null>(null);
  const captureTrigger = useRef<HTMLButtonElement | null>(null);
  const nameTrigger = useRef<HTMLElement | null>(null);
  const editTrigger = useRef<HTMLElement | null>(null);

  const [captureOpen, setCaptureOpen] = useState(false);
  const [nameTarget, setNameTarget] = useState<{
    snapshotId: string;
    versionIds: string[];
  } | null>(null);
  const [nameBusy, setNameBusy] = useState(false);
  const [nameError, setNameError] = useState<string | null>(null);
  const [editVersion, setEditVersion] = useState<DocumentVersion | null>(null);
  const [versionActionBusy, setVersionActionBusy] = useState<string | null>(
    null,
  );
  const [versionActionError, setVersionActionError] = useState<string | null>(
    null,
  );
  const [pendingRestore, setPendingRestore] = useState<{
    target: HistoryRestoreTarget;
    context: DocumentSnapshotHistoryRenderContext;
    prepared?: PreparedHistoryRestore;
    label: string;
  } | null>(null);
  const [internalRestoreError, setInternalRestoreError] = useState<
    string | null
  >(null);
  const [restoreBusy, setRestoreBusy] = useState(false);

  useEffect(
    () => () => {
      preparationGeneration.current++;
    },
    [],
  );

  const [histories, loadMore, loadingMore, list] = useDocumentHistory(
    workspaceId,
    pageId,
    namedOnly,
    active,
  );
  const [overview, loadingOverview, named] = useDocumentVersioningOverview(
    graphQLService,
    workspaceId,
    pageId,
    active,
  );
  const selected = useHistorySelection({
    workspaceId,
    docId: pageId,
    histories,
    overview,
    overviewLoading: loadingOverview,
    historyLoading: list.loading,
    visible: active,
    selection: navigation.state.selection,
    onSelectionChange: navigation.select,
    selectInitial: !navigation.state.invalid,
  });

  useEffect(() => {
    preparationGeneration.current++;
    setPendingRestore(null);
    setInternalRestoreError(null);
  }, [selected.selection, active]);

  const invalidMode = !enableDiff && navigation.state.mode !== "preview";
  const failed =
    navigation.state.invalid ||
    invalidMode ||
    selected.unavailable ||
    list.error ||
    named.error ||
    selected.error;

  const namedVersions = sortNamedDocumentVersions(
    overview?.documentVersions ?? [],
  );

  const nameHistory = async (name: string, description: string | null) => {
    if (!nameTarget || nameBusy || !canName) return;
    setNameBusy(true);
    setNameError(null);
    try {
      const data = await graphQLService.gql({
        query: nameDocumentHistoryStateMutation,
        variables: {
          workspaceId,
          docId: pageId,
          historyId: nameTarget.snapshotId,
          name,
          description,
          expectedVersionIds: nameTarget.versionIds,
        },
      });
      selected.select({
        snapshotId: nameTarget.snapshotId,
        versionId: data.nameDocumentHistoryState.id,
      });
      setNameTarget(null);
      await Promise.all([list.retry(), named.retry()]);
    } catch (error) {
      setNameError(
        error instanceof Error
          ? error.message
          : t["com.myoxus.sidebar.document-versions.error.create-failed"](),
      );
      await Promise.all([list.retry(), named.retry()]);
    } finally {
      setNameBusy(false);
    }
  };

  const updateVersion = async (label: string, description: string | null) => {
    if (!canName || !editVersion || versionActionBusy) return;
    setVersionActionBusy(editVersion.id);
    setVersionActionError(null);
    try {
      await graphQLService.gql({
        query: updateDocumentVersionMutation,
        variables: { id: editVersion.id, label, description },
      });
      setEditVersion(null);
      await named.retry();
    } catch (error) {
      setVersionActionError(
        error instanceof Error
          ? error.message
          : t["com.myoxus.sidebar.document-versions.error.update-failed"](),
      );
    } finally {
      setVersionActionBusy(null);
    }
  };

  const togglePin = async (version: DocumentVersion) => {
    if (!canName || versionActionBusy) return;
    setVersionActionBusy(version.id);
    setVersionActionError(null);
    try {
      await graphQLService.gql({
        query: version.isPinned
          ? unpinDocumentVersionMutation
          : pinDocumentVersionMutation,
        variables: { id: version.id },
      });
      await named.retry();
    } catch (error) {
      setVersionActionError(
        error instanceof Error
          ? error.message
          : t["com.myoxus.sidebar.document-versions.error.pin-failed"](),
      );
    } finally {
      setVersionActionBusy(null);
    }
  };

  const renderContext: DocumentSnapshotHistoryRenderContext | null =
    selected.metadata
      ? {
          snapshotId: selected.metadata.snapshotId,
          metadata: selected.metadata,
          selectedVersion: selected.selectedVersion,
          timestamp: selected.timestamp,
        }
      : null;

  const restoreAvailable = Boolean(
    onRestore &&
    canRestore &&
    renderContext &&
    selected.timestamp &&
    selected.restoreTarget &&
    !loadingOverview &&
    !named.error &&
    !navigation.state.invalid &&
    !isRestoring &&
    !restoreBusy,
  );

  const onRequestRestore = async () => {
    if (!restoreAvailable || !renderContext || !selected.restoreTarget) return;
    const generation = ++preparationGeneration.current;
    const timestampLabel = selected.timestamp
      ? formatDateTime(selected.timestamp)
      : renderContext.snapshotId;
    const label = selected.selectedVersion?.label
      ? `${selected.selectedVersion.label} · ${timestampLabel}`
      : timestampLabel;
    let prepared: PreparedHistoryRestore | undefined;
    if (prepareRestore) {
      try {
        const result = await prepareRestore(
          selected.restoreTarget,
          renderContext,
        );
        if (!result || generation !== preparationGeneration.current) return;
        prepared = result;
      } catch (error) {
        setInternalRestoreError(
          error instanceof Error
            ? error.message
            : t["com.myoxus.sidebar.document-versions.error.load-failed"](),
        );
        return;
      }
    }
    if (generation !== preparationGeneration.current) return;
    setInternalRestoreError(null);
    setPendingRestore({
      target: selected.restoreTarget,
      context: renderContext,
      prepared,
      label,
    });
  };

  const effectiveRestoreError = externalRestoreError ?? internalRestoreError;
  const showPreviewHeader = Boolean(renderContext && (enableDiff || onRestore));

  return (
    <>
      <Grid
        data-testid="document-history-view"
        align="stretch"
        display="flex"
        flex="1 1 auto"
        w="100%"
        styles={{ root: { flexDirection: "column" }, inner: { flex: 1 } }}
      >
        <Grid.Col span={4} display="flex" mih={0}>
          <Stack flex="1 1 0" mih={0}>
            {canCapture ? (
              <Group justify="flex-end">
                <Button
                  ref={captureTrigger}
                  data-testid="history-save-current-state"
                  onClick={() => setCaptureOpen(true)}
                >
                  {t[
                    "com.myoxus.sidebar.document-versions.action.save-state"
                  ]()}
                </Button>
              </Group>
            ) : null}
            {canName ? (
              <HistoryTimeline
                historyList={histories}
                namedVersions={namedVersions}
                onLoadMore={loadMore}
                loadingMore={loadingMore}
                selection={selected.selection}
                onSelectionChange={selected.select}
                canName={canName}
                onName={(snapshotId, versionIds, opener) => {
                  nameTrigger.current = opener ?? null;
                  setNameError(null);
                  setNameTarget({ snapshotId, versionIds });
                }}
                onEdit={(version, opener) => {
                  editTrigger.current = opener ?? null;
                  setVersionActionError(null);
                  setEditVersion(version);
                }}
                onTogglePin={(version) => void togglePin(version)}
                versionActionBusy={versionActionBusy}
                namedOnly={namedOnly}
                onNamedOnlyChange={setNamedOnly}
              />
            ) : (
              <HistoryTimeline
                historyList={histories}
                namedVersions={namedVersions}
                onLoadMore={loadMore}
                loadingMore={loadingMore}
                selection={selected.selection}
                onSelectionChange={selected.select}
                canName={false}
                versionActionBusy={null}
                namedOnly={namedOnly}
                onNamedOnlyChange={setNamedOnly}
              />
            )}
          </Stack>
        </Grid.Col>
        <Grid.Col span={8} display="flex" mih={0} miw={0}>
          <Stack flex="1 1 0" mih={0} miw={0}>
            {effectiveRestoreError ? (
              <SettingsNotice tone="error">
                {effectiveRestoreError}
              </SettingsNotice>
            ) : null}
            {versionActionError ? (
              <SettingsNotice tone="error">{versionActionError}</SettingsNotice>
            ) : null}
            {failed ? (
              <SettingsNotice tone="error">
                {t["com.myoxus.sidebar.document-versions.error.load-failed"]()}
                {!navigation.state.invalid && !invalidMode && (
                  <Button
                    onClick={() => {
                      void list.retry();
                      void named.retry();
                      void selected.retry();
                    }}
                  >
                    {t["Retry"]()}
                  </Button>
                )}
              </SettingsNotice>
            ) : renderContext ? (
              <>
                {showPreviewHeader ? (
                  <Stack
                    component="header"
                    data-myoxus-ui-role="page-history-preview-header"
                    data-capture-time={renderContext.timestamp}
                  >
                    <Group justify="space-between">
                      <MyoxusText data-myoxus-ui-role="page-history-preview-title">
                        {renderContext.selectedVersion?.label ?? docTitle ?? ""}
                      </MyoxusText>
                      {renderContext.timestamp ? (
                        <MyoxusText
                          data-myoxus-ui-role="page-history-preview-timestamp"
                          tone="secondary"
                        >
                          {formatDateTime(renderContext.timestamp)}
                        </MyoxusText>
                      ) : null}
                      {onRestore ? (
                        <Button
                          ref={restoreTrigger}
                          data-testid="history-restore-selected"
                          disabled={!restoreAvailable}
                          onClick={() => void onRequestRestore()}
                        >
                          {t[
                            "com.myoxus.sidebar.document-versions.action.restore"
                          ]()}
                        </Button>
                      ) : null}
                    </Group>
                    {enableDiff ? (
                      <MyoxusSegmentedControl
                        layout="fluid"
                        aria-label={t["com.myoxus.history.version-history"]()}
                        data={[
                          {
                            value: "preview",
                            label: t["com.myoxus.history.mode.preview"](),
                            testId: "history-mode-preview",
                          },
                          {
                            value: "changes",
                            label: t["com.myoxus.history.mode.changes"](),
                            testId: "history-mode-changes",
                          },
                        ]}
                        value={navigation.state.mode}
                        onChange={(value) =>
                          navigation.setMode(
                            value === "changes" ? "changes" : "preview",
                          )
                        }
                      />
                    ) : null}
                  </Stack>
                ) : null}
                {enableDiff && navigation.state.mode === "changes" ? (
                  renderContext.timestamp ? (
                    <Scrollable.Root flex="1 1 auto" minHeight={0}>
                      <Scrollable.Viewport fill>
                        <DocumentVersionDiffViewer
                          visible={active}
                          workspace={workspace}
                          docId={pageId}
                          snapshotId={renderContext.snapshotId}
                          captureTime={renderContext.timestamp}
                          label={renderContext.selectedVersion?.label}
                          graphqlService={graphQLService}
                        />
                      </Scrollable.Viewport>
                      <Scrollable.Scrollbar />
                    </Scrollable.Root>
                  ) : (
                    <Loading />
                  )
                ) : (
                  children(renderContext.snapshotId, renderContext)
                )}
              </>
            ) : list.loading ||
              loadingOverview ||
              selected.loading ||
              selected.selection ||
              histories.length ? (
              <Loading />
            ) : (
              <SettingsNotice>
                {t["com.myoxus.history.empty-prompt.title"]()}
              </SettingsNotice>
            )}
          </Stack>
        </Grid.Col>
      </Grid>
      {(canName || canCapture || onRestore) && (
        <ModalStack>
          {onRestore ? (
            <ConfirmModal
              stackId="history-restore"
              returnFocusRef={restoreTrigger}
              open={pendingRestore !== null}
              onOpenChange={(open) => {
                if (!open) setPendingRestore(null);
              }}
              title={t["com.myoxus.sidebar.document-versions.restore.title"]({
                label: pendingRestore?.label ?? "",
              })}
              description={t[
                "com.myoxus.sidebar.document-versions.restore.description"
              ]()}
              cancelText={t["Cancel"]()}
              contentOptions={{
                "data-testid": "confirm-restore-history-modal",
              }}
              confirmText={t[
                "com.myoxus.history.confirm-restore-modal.restore"
              ]()}
              confirmButtonOptions={{
                variant: "primary",
                disabled: !restoreAvailable,
                "data-testid": "confirm-restore-history-button",
              }}
              onConfirm={async () => {
                if (!pendingRestore || !restoreAvailable || !active) return;
                setRestoreBusy(true);
                setInternalRestoreError(null);
                try {
                  const result = await onRestore(
                    pendingRestore.target,
                    pendingRestore.context,
                    pendingRestore.prepared,
                  );
                  restoreTrigger.current = null;
                  if (result?.refreshError) {
                    notify.warning(
                      {
                        title:
                          t[
                            "com.myoxus.sidebar.document-versions.restore.refresh-warning.title"
                          ](),
                        message:
                          t[
                            "com.myoxus.sidebar.document-versions.restore.refresh-warning.description"
                          ](),
                        actions: [
                          {
                            key: "refresh-restored-document",
                            label: t["com.myoxus.sidebar.action.refresh"](),
                            onClick: () => {
                              void Promise.all([
                                list.refresh(),
                                named.refresh(),
                                selected.refresh(),
                                metadataCache?.hydrateMetadata(
                                  pageId,
                                  undefined,
                                  { refresh: true },
                                ),
                                result.retryRefresh?.(),
                                onRefreshRestored?.(),
                              ])
                                .then(() => onRestored?.())
                                .catch((error) =>
                                  notify.error(
                                    error instanceof Error
                                      ? error
                                      : String(error),
                                  ),
                                );
                            },
                          },
                        ],
                      },
                      { duration: 0 },
                    );
                    return;
                  }
                  await Promise.all([
                    list.retry(),
                    named.retry(),
                    selected.retry(),
                  ]);
                  onRestored?.();
                } catch (error) {
                  setInternalRestoreError(
                    error instanceof Error
                      ? error.message
                      : t[
                          "com.myoxus.sidebar.document-versions.error.load-failed"
                        ](),
                  );
                } finally {
                  setRestoreBusy(false);
                  setPendingRestore(null);
                }
              }}
            />
          ) : null}
          {canName ? (
            <>
              <DocumentVersionNameModal
                returnFocusRef={nameTrigger}
                busy={nameBusy}
                error={nameError}
                onClose={() => {
                  setNameTarget(null);
                  setNameError(null);
                }}
                onSubmit={(name, description) => {
                  void nameHistory(name, description);
                }}
                open={nameTarget !== null}
                stackId="history-name"
                testId="history-name-modal"
                title={t["com.myoxus.history.action.name"]()}
              />
              <DocumentVersionNameModal
                returnFocusRef={editTrigger}
                busy={versionActionBusy === editVersion?.id}
                error={versionActionError}
                initialDescription={editVersion?.description}
                initialLabel={editVersion?.label}
                onClose={() => {
                  setEditVersion(null);
                  setVersionActionError(null);
                }}
                onSubmit={(label, description) =>
                  void updateVersion(label, description)
                }
                open={editVersion !== null}
                stackId="history-edit-version"
                testId="history-edit-version-modal"
                title={t[
                  "com.myoxus.sidebar.document-versions.modal.edit-title"
                ]()}
              />
            </>
          ) : null}
          {canCapture ? (
            <DocumentHistoryCaptureDialog
              returnFocusRef={captureTrigger}
              beforeCapture={beforeCapture ?? (async () => {})}
              docId={pageId}
              graphqlService={graphQLService}
              onCaptured={async (captured) => {
                selected.select({
                  snapshotId: captured.historyId,
                  versionId: captured.version?.id,
                });
                await Promise.all([list.retry(), named.retry()]);
              }}
              onOpenChange={setCaptureOpen}
              open={captureOpen}
              workspaceId={workspaceId}
            />
          ) : null}
        </ModalStack>
      )}
    </>
  );
}

/** Backwards-compatible read-only history view for Workbook detail pages. */
export function WorkbookHistoryView({
  pageId,
  children,
}: {
  pageId: string;
  children: (id: string) => ReactNode;
}) {
  return (
    <DocumentSnapshotHistoryView pageId={pageId}>
      {(id) => children(id)}
    </DocumentSnapshotHistoryView>
  );
}
