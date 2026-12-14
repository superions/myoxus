import { EditorFrameNavigator } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/frame-navigator";
import type { WorkspacePresentationTemplateDescriptor } from "@myoxus/core/modules/template-doc";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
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
  DetailPageContextScrollRoot,
  DisclosureCard,
  DisclosureCardIndicator,
  DisclosureCardTrigger,
  Divider,
  Group,
  IconButton,
  MediaPreviewFrame,
  MediaPreviewImage,
  MyoxusText,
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
import { isFrameBlock } from "@virgultum/editor/blocks/frame";
import {
  FrameNavigatorController,
  type PresentationTemplateApplyPayload,
} from "@virgultum/editor/fragments/frame-panel";
import { Bound } from "@virgultum/editor/global/gfx";
import type { EditorHost } from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import { usePresentationTemplates } from "./use-presentation-templates";

const FRAME_FIT_PADDING = [20, 20, 20, 20] as const;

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
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [layoutPickerOpen, setLayoutPickerOpen] = useState(false);
  const [designPickerOpen, setDesignPickerOpen] = useState(false);
  const [notesExpanded, setNotesExpanded] = useState(true);
  const [viewportRevision, setViewportRevision] = useState(0);

  useEffect(() => {
    const gfx = editor?.std.getOptional(GfxControllerIdentifier);
    if (!gfx) return undefined;
    const bump = () => setViewportRevision((v) => v + 1);
    const subSel = gfx.selection.slots.updated.subscribe(bump);
    const subVp = gfx.viewport.viewportUpdated.subscribe(bump);
    return () => {
      subSel.unsubscribe();
      subVp.unsubscribe();
    };
  }, [editor]);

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
    void viewportRevision;
    if (frames.length === 0) return null;
    if (selectedIds.length > 0) {
      const match = frames.find((frame) => frame.id === selectedIds[0]);
      if (match) return match;
    }
    const gfx = editor?.std.getOptional(GfxControllerIdentifier);
    if (gfx) {
      const directFrame = gfx.selection.selectedElements.find((el) =>
        isFrameBlock(el),
      );
      if (directFrame) {
        const match = frames.find((frame) => frame.id === directFrame.id);
        if (match) return match;
      }
      if (gfx.viewport.width > 0 && gfx.viewport.height > 0) {
        const { x: cx, y: cy } = gfx.viewport.center;
        let best = frames[0];
        let bestDist = Number.POSITIVE_INFINITY;
        for (const frame of frames) {
          const model = editor?.store.getBlock(frame.id)?.model as
            { xywh?: string } | undefined;
          if (!model?.xywh) continue;
          const b = Bound.deserialize(model.xywh);
          if (cx >= b.x && cx <= b.x + b.w && cy >= b.y && cy <= b.y + b.h) {
            return frame;
          }
          const dx = b.x + b.w / 2 - cx;
          const dy = b.y + b.h / 2 - cy;
          const dist = dx * dx + dy * dy;
          if (dist < bestDist) {
            bestDist = dist;
            best = frame;
          }
        }
        return best;
      }
    }
    return frames[0];
  }, [editor, frames, selectedIds, viewportRevision]);

  const closeLayoutPicker = useCallback(() => setLayoutPickerOpen(false), []);
  const closeDesignPicker = useCallback(() => setDesignPickerOpen(false), []);

  const {
    templates,
    activeTemplate,
    applyingAction,
    failedPreviewUrls,
    markPreviewFailed,
    handleAddSlideFromLayout,
    handleApplyDesign,
  } = usePresentationTemplates({
    controller,
    readonly,
    deckTemplateId: deckMeta?.templateId,
    providedTemplates,
    loadTemplatePayload,
    onLayoutAdded: closeLayoutPicker,
    onDesignApplied: closeDesignPicker,
  });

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
      <Box flex={1} mih={0} h="100%">
        <DetailPageContextScrollRoot>
          <Scrollable.Viewport>
            <EditorFrameNavigator
              controller={controller}
              emptyLabel={labels.emptyPlaceholder}
              onEnterPresentation={() => workbench?.closeContextPanel()}
            />
          </Scrollable.Viewport>
          <Scrollable.Scrollbar />
        </DetailPageContextScrollRoot>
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
