import { EditorFrameNavigator } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/frame-navigator";
import { DocsService } from "@myoxus/core/modules/doc";
import {
  TemplateDocService,
  type WorkspacePresentationTemplateDescriptor,
} from "@myoxus/core/modules/template-doc";
import { extractPresentationTemplateApplyPayload } from "@myoxus/core/modules/template-doc/services/presentation-template-materializer";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import {
  LayoutTemplateIcon,
  PaletteIcon,
  PlusIcon,
  PresentationIcon,
  SettingsIcon,
} from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Box,
  Button,
  Card,
  DisclosureCard,
  DisclosureCardIndicator,
  DisclosureCardTrigger,
  Divider,
  Group,
  IconButton,
  MediaPreviewFrame,
  MediaPreviewImage,
  MyoxusText,
  notify,
  Popover,
  PopoverContent,
  PopoverTarget,
  Scrollable,
  SettingsSwitchRow,
  SimpleGrid,
  Stack,
  Textarea,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  FrameNavigatorController,
  type PresentationTemplateApplyPayload,
} from "@virgultum/editor/fragments/frame-panel";
import type { EditorHost } from "@virgultum/editor/std";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

const FRAME_FIT_PADDING = [20, 20, 20, 20] as const;

type CachedTemplatePayload = {
  applyPayload: PresentationTemplateApplyPayload;
  assetsUploaded: boolean;
  assets: Array<{ key: string; blob: Blob }>;
};

export interface EditorFramePanelProps {
  editor: EditorHost | null;
  /** Optional override for unit tests rendering outside a full Workspace DI scope. */
  presentationTemplates?: readonly WorkspacePresentationTemplateDescriptor[];
  /** Optional decoded payload loader override for unit tests. */
  loadTemplatePayload?: (
    template: WorkspacePresentationTemplateDescriptor,
  ) => Promise<PresentationTemplateApplyPayload>;
}

/** Desktop Frames sidecard backed directly by {@link FrameNavigatorController}. */
export const EditorFramePanel = ({
  editor,
  presentationTemplates: providedTemplates,
  loadTemplatePayload,
}: EditorFramePanelProps) => {
  const t = useI18n();
  const docsService = useServiceOptional(DocsService);
  const templateDocService = useServiceOptional(TemplateDocService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [layoutPickerOpen, setLayoutPickerOpen] = useState(false);
  const [designPickerOpen, setDesignPickerOpen] = useState(false);
  const [notesExpanded, setNotesExpanded] = useState(true);
  const [fetchedTemplates, setFetchedTemplates] = useState<
    WorkspacePresentationTemplateDescriptor[]
  >([]);
  const [failedPreviewUrls, setFailedPreviewUrls] = useState<
    ReadonlySet<string>
  >(() => new Set());
  const markPreviewFailed = useCallback((url: string) => {
    setFailedPreviewUrls((prev) => {
      if (prev.has(url)) return prev;
      const next = new Set(prev);
      next.add(url);
      return next;
    });
  }, []);
  const [applyingAction, setApplyingAction] = useState(false);
  const applyingRef = useRef(false);
  const payloadCacheRef = useRef(new Map<string, CachedTemplatePayload>());

  const controller = useMemo(
    () =>
      new FrameNavigatorController(editor, {
        fitPadding: FRAME_FIT_PADDING,
      }),
    // Keep controller identity stable across mode switches; `setHost` updates it below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );

  useEffect(() => {
    controller.setHost(editor);
  }, [controller, editor]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
  );
  const { frames, selectedIds, settings, readonly, deckMeta } = state;
  const hasFrames = frames.length > 0;
  const selectedFrame = useMemo(() => {
    if (selectedIds.length === 0) return null;
    return frames.find((frame) => frame.id === selectedIds[0]) ?? null;
  }, [frames, selectedIds]);

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (providedTemplates !== undefined) return;
    if (!templateDocService || workspace?.flavour === "local") {
      setFetchedTemplates([]);
      return;
    }
    let active = true;
    void templateDocService
      .listPresentationTemplates(t.language)
      .then((list) => {
        if (active) setFetchedTemplates(list);
      })
      .catch(() => {
        if (active) setFetchedTemplates([]);
      });
    return () => {
      active = false;
    };
  }, [
    providedTemplates,
    t.language,
    templateDocService,
    workspace?.flavour,
    workspace?.id,
  ]);

  const templates = providedTemplates ?? fetchedTemplates;
  useEffect(() => {
    setFailedPreviewUrls(new Set());
  }, [templates]);
  const activeTemplate = useMemo(() => {
    if (templates.length === 0) return null;
    if (deckMeta?.templateId) {
      const bound = templates.find(
        (item) =>
          item.slug === deckMeta.templateId ||
          item.templateId === deckMeta.templateId,
      );
      if (bound) return bound;
    }
    return templates[0];
  }, [deckMeta?.templateId, templates]);

  const resolveTemplatePayload = useCallback(
    async (
      template: WorkspacePresentationTemplateDescriptor,
    ): Promise<PresentationTemplateApplyPayload> => {
      const cacheKey = `${workspace?.id ?? "local"}:${template.revisionId}`;
      const cached = payloadCacheRef.current.get(cacheKey);
      if (cached) {
        return cached.applyPayload;
      }
      if (loadTemplatePayload) {
        const applyPayload = await loadTemplatePayload(template);
        payloadCacheRef.current.set(cacheKey, {
          applyPayload,
          assetsUploaded: true,
          assets: [],
        });
        return applyPayload;
      }
      if (!templateDocService) {
        throw new Error("TemplateDocService unavailable");
      }
      const rawPayload =
        await templateDocService.fetchPresentationLayoutsPayload(
          template.layoutsUrl,
        );
      const extracted = extractPresentationTemplateApplyPayload(
        rawPayload,
        template,
      );
      if (extracted.assets.length > 0 && workspace) {
        const blobSync = workspace.docCollection.blobSync;
        for (const asset of extracted.assets) {
          await blobSync.set(asset.key, asset.blob);
          if (workspace.flavour !== "local") {
            const uploaded = await Promise.resolve(blobSync.upload(asset.key));
            if (uploaded !== true) {
              throw new Error(`Template asset upload failed: ${asset.key}`);
            }
          }
        }
      }
      payloadCacheRef.current.set(cacheKey, {
        applyPayload: extracted.applyPayload,
        assetsUploaded: true,
        assets: extracted.assets,
      });
      return extracted.applyPayload;
    },
    [loadTemplatePayload, templateDocService, workspace],
  );

  const handleAddSlideFromLayout = useCallback(
    async (
      template: WorkspacePresentationTemplateDescriptor,
      layoutId: string,
    ) => {
      if (applyingRef.current || readonly) return;
      const targetDocId = controller.host?.store.id;
      if (!targetDocId) return;
      applyingRef.current = true;
      setApplyingAction(true);
      try {
        const payload = await resolveTemplatePayload(template);
        if (
          !mountedRef.current ||
          controller.host?.store.id !== targetDocId ||
          controller.host?.store.readonly
        ) {
          return;
        }
        const snapshot =
          payload.layouts.find(
            (item) => item.id.toLowerCase() === layoutId.toLowerCase(),
          ) ?? payload.layouts[0];
        if (!snapshot) {
          controller.createSlideFrame();
        } else {
          controller.createSlideFromLayout(snapshot, snapshot.id);
        }
        setLayoutPickerOpen(false);
      } catch {
        if (mountedRef.current && controller.host?.store.id === targetDocId) {
          notify.error({
            title: t["com.myoxus.sidebar.frame.deck-design.failed"](),
          });
        }
      } finally {
        applyingRef.current = false;
        if (mountedRef.current) {
          setApplyingAction(false);
        }
      }
    },
    [controller, readonly, resolveTemplatePayload, t],
  );

  const handleApplyDesign = useCallback(
    async (template: WorkspacePresentationTemplateDescriptor) => {
      if (applyingRef.current || readonly) return;
      const targetDocId = controller.host?.store.id;
      if (!targetDocId) return;
      applyingRef.current = true;
      setApplyingAction(true);
      try {
        const payload = await resolveTemplatePayload(template);
        if (
          !mountedRef.current ||
          controller.host?.store.id !== targetDocId ||
          controller.host?.store.readonly
        ) {
          return;
        }
        if (controller.applyPresentationTemplate(payload)) {
          const docRecord = docsService?.list.doc$(targetDocId).value;
          if (docRecord && docRecord.primaryMode$.value !== "presentation") {
            void docRecord.setPrimaryMode("presentation");
          }
          notify.success({
            title: t["com.myoxus.sidebar.frame.deck-design.applied"](),
          });
        }
        setDesignPickerOpen(false);
      } catch {
        if (mountedRef.current && controller.host?.store.id === targetDocId) {
          notify.error({
            title: t["com.myoxus.sidebar.frame.deck-design.failed"](),
          });
        }
      } finally {
        applyingRef.current = false;
        if (mountedRef.current) {
          setApplyingAction(false);
        }
      }
    },
    [controller, docsService, readonly, resolveTemplatePayload, t],
  );

  const slideCountLabel =
    frames.length === 1
      ? t["com.myoxus.sidebar.frame.slide-count_one"]({ count: 1 })
      : t["com.myoxus.sidebar.frame.slide-count_other"]({
          count: frames.length,
        });

  const labels = useMemo(
    () => ({
      allFramesSettings: t["com.myoxus.sidebar.frame.all-frames-settings"](),
      addSlide: t["com.myoxus.sidebar.frame.add-slide"](),
      addSlideFromLayout: t["com.myoxus.sidebar.frame.add-slide-layout"](),
      layoutPickerTitle: t["com.myoxus.sidebar.frame.layout-picker.title"](),
      deckDesign: t["com.myoxus.sidebar.frame.deck-design"](),
      deckDesignTitle: t["com.myoxus.sidebar.frame.deck-design.title"](),
      deckDesignHint: t["com.myoxus.sidebar.frame.deck-design.hint"](),
      activeDesign: t["com.myoxus.common.active"](),
      presentation: t["com.myoxus.sidebar.frame.presentation"](),
      presentationDisabledTooltip:
        t["com.myoxus.editor.presentation.no-frame-toast"](),
      previewSettings: t["com.myoxus.sidebar.frame.preview-settings"](),
      fillScreen: t["com.myoxus.sidebar.frame.fill-screen"](),
      playbackSettings: t["com.myoxus.sidebar.frame.playback-settings"](),
      darkBackground: t["com.myoxus.sidebar.frame.dark-background"](),
      hideToolbar: t["com.myoxus.sidebar.frame.hide-toolbar"](),
      emptyPlaceholder: t["com.myoxus.sidebar.frame.empty-placeholder"](),
      speakerNotes: t["com.myoxus.sidebar.frame.speaker-notes"](),
      speakerNotesPlaceholder:
        t["com.myoxus.sidebar.frame.speaker-notes.placeholder"](),
      speakerNotesSelectSlide:
        t["com.myoxus.sidebar.frame.speaker-notes.select-slide"](),
      speakerNotesEmpty: t["com.myoxus.sidebar.frame.speaker-notes.empty"](),
    }),
    [t],
  );

  return (
    <Stack h="100%" mih={0} w="100%" data-myoxus-ui-role="frame-panel-root">
      <Group
        justify="space-between"
        align="center"
        wrap="nowrap"
        data-myoxus-ui-role="frame-panel-actions"
      >
        <Badge data-testid="frame-panel-count">{slideCountLabel}</Badge>
        <Group wrap="nowrap">
          {!readonly && (
            <IconButton
              aria-label={labels.addSlide}
              data-testid="frame-panel-add-slide"
              tooltip={labels.addSlide}
              tooltipOptions={{ side: "bottom" }}
              disabled={applyingAction}
              onClick={() => controller.createSlideFrame()}
            >
              <PlusIcon />
            </IconButton>
          )}
          {!readonly && activeTemplate && activeTemplate.layouts.length > 0 && (
            <Popover
              opened={layoutPickerOpen}
              onChange={setLayoutPickerOpen}
              position="bottom-end"
              contentMeasure="reading"
              fitViewport
            >
              <PopoverTarget>
                <IconButton
                  aria-label={labels.addSlideFromLayout}
                  data-testid="frame-panel-layout-picker-trigger"
                  tooltip={
                    layoutPickerOpen ? undefined : labels.addSlideFromLayout
                  }
                  tooltipOptions={{ side: "bottom" }}
                  disabled={applyingAction}
                  onClick={() => {
                    setDesignPickerOpen(false);
                    setSettingsOpen(false);
                    setLayoutPickerOpen((open) => !open);
                  }}
                >
                  <LayoutTemplateIcon />
                </IconButton>
              </PopoverTarget>
              <PopoverContent>
                <Stack data-testid="frame-panel-layout-picker">
                  <MyoxusText
                    component="span"
                    fallbackSlot="body-small"
                    tone="secondary"
                    typographySlot="caption"
                  >
                    {labels.layoutPickerTitle}
                  </MyoxusText>
                  <Scrollable.Root>
                    <Scrollable.Viewport autosize maxHeight="selector">
                      <SimpleGrid cols={2} pe="xs">
                        {activeTemplate.layouts.map((layout) => (
                          <Card
                            key={layout.id}
                            component="button"
                            type="button"
                            disabled={applyingAction}
                            interactive
                            withBorder
                            padding="sm"
                            data-testid={`frame-layout-option-${layout.id}`}
                            onClick={() =>
                              void handleAddSlideFromLayout(
                                activeTemplate,
                                layout.id,
                              )
                            }
                          >
                            <Stack>
                              <MediaPreviewFrame
                                aspectRatio="16 / 9"
                                fit="cover"
                              >
                                {failedPreviewUrls.has(layout.previewUrl) ? (
                                  <MyoxusText
                                    tone="secondary"
                                    typographySlot="caption"
                                    truncate
                                  >
                                    {layout.title}
                                  </MyoxusText>
                                ) : (
                                  <MediaPreviewImage
                                    src={layout.previewUrl}
                                    alt={layout.title}
                                    fit="cover"
                                    onError={() =>
                                      markPreviewFailed(layout.previewUrl)
                                    }
                                  />
                                )}
                              </MediaPreviewFrame>
                              <MyoxusText truncate typographySlot="caption">
                                {layout.title}
                              </MyoxusText>
                            </Stack>
                          </Card>
                        ))}
                      </SimpleGrid>
                    </Scrollable.Viewport>
                  </Scrollable.Root>
                </Stack>
              </PopoverContent>
            </Popover>
          )}
          {!readonly && templates.length > 0 && (
            <Popover
              opened={designPickerOpen}
              onChange={setDesignPickerOpen}
              position="bottom-end"
              contentMeasure="reading"
              fitViewport
            >
              <PopoverTarget>
                <IconButton
                  aria-label={labels.deckDesign}
                  data-testid="frame-panel-deck-design-trigger"
                  tooltip={designPickerOpen ? undefined : labels.deckDesign}
                  tooltipOptions={{ side: "bottom" }}
                  disabled={applyingAction}
                  onClick={() => {
                    setLayoutPickerOpen(false);
                    setSettingsOpen(false);
                    setDesignPickerOpen((open) => !open);
                  }}
                >
                  <PaletteIcon />
                </IconButton>
              </PopoverTarget>
              <PopoverContent>
                <Stack data-testid="frame-panel-deck-design-picker">
                  <MyoxusText
                    component="span"
                    fallbackSlot="body-small"
                    tone="secondary"
                    typographySlot="caption"
                  >
                    {labels.deckDesignTitle}
                  </MyoxusText>
                  <MyoxusText tone="secondary" typographySlot="caption">
                    {labels.deckDesignHint}
                  </MyoxusText>
                  <Scrollable.Root>
                    <Scrollable.Viewport autosize maxHeight="selector">
                      <SimpleGrid cols={2} pe="xs">
                        {templates.map((template) => {
                          const isActive =
                            deckMeta?.templateId === template.slug ||
                            deckMeta?.templateId === template.templateId;
                          return (
                            <Card
                              key={template.revisionId}
                              component="button"
                              type="button"
                              disabled={applyingAction}
                              interactive
                              withBorder
                              padding="sm"
                              data-testid={`frame-design-option-${template.slug}`}
                              onClick={() => void handleApplyDesign(template)}
                            >
                              <Stack>
                                <MediaPreviewFrame
                                  aspectRatio="16 / 9"
                                  fit="cover"
                                >
                                  {failedPreviewUrls.has(template.coverUrl) ? (
                                    <MyoxusText
                                      tone="secondary"
                                      typographySlot="caption"
                                      truncate
                                    >
                                      {template.title}
                                    </MyoxusText>
                                  ) : (
                                    <MediaPreviewImage
                                      src={template.coverUrl}
                                      alt={template.title}
                                      fit="cover"
                                      onError={() =>
                                        markPreviewFailed(template.coverUrl)
                                      }
                                    />
                                  )}
                                </MediaPreviewFrame>
                                <Group justify="space-between" wrap="nowrap">
                                  <MyoxusText
                                    truncate
                                    typographySlot="body-small"
                                  >
                                    {template.title}
                                  </MyoxusText>
                                  {isActive ? (
                                    <Badge tone="info">
                                      {labels.activeDesign}
                                    </Badge>
                                  ) : null}
                                </Group>
                                {template.description ? (
                                  <MyoxusText
                                    tone="secondary"
                                    typographySlot="caption"
                                    lineClamp={2}
                                  >
                                    {template.description}
                                  </MyoxusText>
                                ) : null}
                              </Stack>
                            </Card>
                          );
                        })}
                      </SimpleGrid>
                    </Scrollable.Viewport>
                  </Scrollable.Root>
                </Stack>
              </PopoverContent>
            </Popover>
          )}
          <Popover
            opened={settingsOpen}
            onChange={setSettingsOpen}
            position="bottom-start"
          >
            <PopoverTarget>
              <IconButton
                aria-label={labels.allFramesSettings}
                data-testid="context-tool-settings-button"
                tooltip={settingsOpen ? undefined : labels.allFramesSettings}
                tooltipOptions={{ side: "bottom" }}
                onClick={() => {
                  setLayoutPickerOpen(false);
                  setDesignPickerOpen(false);
                  setSettingsOpen((open) => !open);
                }}
              >
                <SettingsIcon />
              </IconButton>
            </PopoverTarget>
            <PopoverContent>
              <Stack>
                <MyoxusText
                  component="span"
                  fallbackSlot="body-small"
                  tone="secondary"
                  typographySlot="caption"
                >
                  {labels.previewSettings}
                </MyoxusText>
                <SettingsSwitchRow
                  checked={settings.fillScreen}
                  label={labels.fillScreen}
                  onCheckedChange={(checked) =>
                    controller.setSetting("fillScreen", checked)
                  }
                />
                <Divider />
                <MyoxusText
                  component="span"
                  fallbackSlot="body-small"
                  tone="secondary"
                  typographySlot="caption"
                >
                  {labels.playbackSettings}
                </MyoxusText>
                <SettingsSwitchRow
                  checked={settings.darkBackground}
                  label={labels.darkBackground}
                  onCheckedChange={(checked) =>
                    controller.setSetting("darkBackground", checked)
                  }
                />
                <SettingsSwitchRow
                  checked={settings.hideToolbar}
                  label={labels.hideToolbar}
                  onCheckedChange={(checked) =>
                    controller.setSetting("hideToolbar", checked)
                  }
                />
              </Stack>
            </PopoverContent>
          </Popover>
          <Tooltip
            content={hasFrames ? undefined : labels.presentationDisabledTooltip}
            side="bottom"
          >
            <span>
              <Button
                data-testid="context-presentation-button"
                disabled={!hasFrames}
                prefix={<PresentationIcon />}
                onClick={() => {
                  workbench?.closeContextPanel();
                  controller.enterPresentationMode();
                }}
              >
                {labels.presentation}
              </Button>
            </span>
          </Tooltip>
        </Group>
      </Group>
      <Box flex={1} mih={0}>
        <EditorFrameNavigator
          controller={controller}
          emptyLabel={labels.emptyPlaceholder}
          onEnterPresentation={() => workbench?.closeContextPanel()}
        />
      </Box>
      {hasFrames ? (
        <DisclosureCard
          withBorder
          expanded={notesExpanded}
          data-testid="frame-panel-speaker-notes"
        >
          <Stack>
            <DisclosureCardTrigger
              fullWidth
              expanded={notesExpanded}
              data-testid="frame-panel-speaker-notes-toggle"
              onClick={() => setNotesExpanded((open) => !open)}
            >
              <DisclosureCardIndicator expanded={notesExpanded} />
              <MyoxusText
                component="span"
                typographySlot="caption"
                tone="secondary"
              >
                {labels.speakerNotes}
              </MyoxusText>
              {selectedFrame ? (
                <MyoxusText
                  component="span"
                  truncate
                  typographySlot="caption"
                  tone="tertiary"
                >
                  {selectedFrame.title}
                </MyoxusText>
              ) : null}
            </DisclosureCardTrigger>
            {notesExpanded ? (
              selectedFrame ? (
                <Textarea
                  aria-label={labels.speakerNotes}
                  data-testid="frame-panel-speaker-notes-input"
                  autosize
                  minRows={2}
                  maxRows={5}
                  readOnly={readonly}
                  placeholder={
                    readonly
                      ? labels.speakerNotesEmpty
                      : labels.speakerNotesPlaceholder
                  }
                  value={selectedFrame.notes}
                  onChange={(nextValue) =>
                    controller.updateNotes(selectedFrame.id, nextValue)
                  }
                />
              ) : (
                <MyoxusText
                  tone="secondary"
                  typographySlot="caption"
                  data-testid="frame-panel-speaker-notes-empty"
                >
                  {labels.speakerNotesSelectSlide}
                </MyoxusText>
              )
            ) : null}
          </Stack>
        </DisclosureCard>
      ) : null}
    </Stack>
  );
};
