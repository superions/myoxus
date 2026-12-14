// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { useExportPage } from "@myoxus/core/components/hooks/myoxus/use-export-page";
import { usePresentationTemplates } from "@myoxus/core/desktop/pages/workspace/detail-page/sidecards/frames/use-presentation-templates";
import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import type { Doc } from "@myoxus/core/modules/doc";
import { EditorService } from "@myoxus/core/modules/editor";
import type { WorkspacePresentationTemplateDescriptor } from "@myoxus/core/modules/template-doc";
import { ViewService, WorkbenchService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import {
  AddTextIcon,
  AlignBottomIcon,
  AlignHorizontalCenterIcon,
  AlignLeftIcon,
  AlignRightIcon,
  AlignTopIcon,
  AlignVerticalCenterIcon,
  ArrowDownBigBottomIcon,
  ArrowDownBigIcon,
  ArrowRightBigIcon,
  ArrowUpBigIcon,
  ArrowUpBigTopIcon,
  BoldIcon,
  BrushIcon,
  BulletedListIcon,
  CheckIcon,
  ChevronDownIcon,
  ColorPanelIcon,
  CurveLineIcon,
  DeleteIcon,
  DiamondIcon,
  DistributeHorizontalIcon,
  DistributeVerticalIcon,
  DuplicateIcon,
  ElbowedLineIcon,
  EllipseIcon,
  EraserIcon,
  ExportIcon,
  FlipDirectionIcon,
  FrameIcon,
  GroupIcon,
  HighLightLinearIcon,
  ImageIcon,
  ItalicIcon,
  LayersIcon,
  LineStyleIcon,
  ListChecksIcon,
  LockIcon,
  MessageSquareTextIcon,
  MinusIcon,
  MoveLeftIcon,
  MoveRightIcon,
  NumberedListIcon,
  PaletteIcon,
  PlayIcon,
  PlusIcon,
  RedoIcon,
  RotateIcon,
  RoundedRectangleIcon,
  SquareIcon,
  StraightLineIcon,
  StrikeThroughIcon,
  TableIcon,
  TextAlignBottomIcon,
  TextAlignCenterIcon,
  TextAlignLeftIcon,
  TextAlignMediumIcon,
  TextAlignRightIcon,
  TextAlignTopIcon,
  TextColorIcon,
  TriangleIcon,
  UnderLineIcon,
  UndoIcon,
  UngroupIcon,
  UnlockIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Button,
  Card,
  ColorSwatch,
  Divider,
  Group,
  IconButton,
  MediaPreviewFrame,
  MediaPreviewImage,
  Menu,
  MenuItem,
  MenuScrollableSection,
  MenuSeparator,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Scrollable,
  SimpleGrid,
  Stack,
  ToolbarQuickGroup,
  ToolbarRibbon,
  ToolbarRibbonRow,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import { TextUtils } from "@virgultum/editor/blocks/surface";
import {
  FrameNavigatorController,
  type PresentationTemplateApplyPayload,
} from "@virgultum/editor/fragments/frame-panel";
import {
  ConnectorMode,
  type ListBulletStyle,
  PointStyle,
  StrokeStyle,
  TextAlign,
  TextVerticalAlign,
} from "@virgultum/editor/model";
import type { EditorHost } from "@virgultum/editor/std";
import {
  type MouseEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  PRESENTATION_FONT_SIZES,
  PRESENTATION_HIGHLIGHT_COLORS,
  PRESENTATION_SLIDE_BG_COLORS,
  PRESENTATION_STANDARD_COLORS,
  PRESENTATION_STROKE_WIDTHS,
  PresentationAuthoringController,
  type PresentationConnectorPreset,
  type PresentationShapePreset,
} from "./controller";

const FRAME_FIT_PADDING = [28, 36, 68, 36] as const;
const TABLE_GRID_ROWS = 6;
const TABLE_GRID_COLS = 6;

function keepEditorFocus(event: MouseEvent) {
  event.preventDefault();
}

function blurTarget(event: MouseEvent<HTMLElement>) {
  event.currentTarget.blur();
}

function ColorSwatchPicker({
  themeColors,
  standardColors,
  activeColor,
  onSelect,
  onClear,
  clearLabel,
  themeTitle,
  standardTitle,
  testIdPrefix,
  columns = 8,
}: {
  themeColors: readonly string[];
  standardColors: readonly string[];
  activeColor: string | null;
  onSelect: (hex: string) => void;
  onClear?: () => void;
  clearLabel?: string;
  themeTitle: string;
  standardTitle: string;
  testIdPrefix: string;
  columns?: number;
}) {
  const normalizedActive = activeColor?.trim().toUpperCase() ?? null;
  return (
    <Stack gap="xs" data-testid={`${testIdPrefix}-palette`}>
      {themeColors.length > 0 && (
        <Stack gap="2xs">
          <MyoxusText
            component="span"
            fallbackSlot="body-small"
            tone="secondary"
            typographySlot="caption"
          >
            {themeTitle}
          </MyoxusText>
          <Group gap="2xs" wrap="wrap">
            {themeColors.map((hex) => {
              const selected = normalizedActive === hex.toUpperCase();
              return (
                <IconButton
                  key={`theme-${hex}`}
                  size="small"
                  variant={selected ? "secondary" : "plain"}
                  aria-label={hex}
                  aria-pressed={selected}
                  data-testid={`${testIdPrefix}-swatch-${hex.slice(1).toLowerCase()}`}
                  onMouseDown={keepEditorFocus}
                  onClick={() => onSelect(hex)}
                >
                  <ColorSwatch
                    color={hex}
                    outlineColor="var(--mantine-color-dimmed)"
                    shape="circle"
                    size={16}
                  />
                </IconButton>
              );
            })}
          </Group>
        </Stack>
      )}
      <Stack gap="2xs">
        <MyoxusText
          component="span"
          fallbackSlot="body-small"
          tone="secondary"
          typographySlot="caption"
        >
          {standardTitle}
        </MyoxusText>
        <SimpleGrid cols={columns} spacing="2xs">
          {standardColors.map((hex) => {
            const selected = normalizedActive === hex.toUpperCase();
            return (
              <IconButton
                key={`std-${hex}`}
                size="small"
                variant={selected ? "secondary" : "plain"}
                aria-label={hex}
                aria-pressed={selected}
                data-testid={`${testIdPrefix}-swatch-${hex.slice(1).toLowerCase()}`}
                onMouseDown={keepEditorFocus}
                onClick={() => onSelect(hex)}
              >
                <ColorSwatch
                  color={hex}
                  outlineColor="var(--mantine-color-dimmed)"
                  shape="circle"
                  size={16}
                />
              </IconButton>
            );
          })}
        </SimpleGrid>
      </Stack>
      {onClear && clearLabel && (
        <>
          <Divider />
          <Button
            variant="plain"
            size="default"
            data-testid={`${testIdPrefix}-clear`}
            onMouseDown={keepEditorFocus}
            onClick={onClear}
          >
            {clearLabel}
          </Button>
        </>
      )}
    </Stack>
  );
}

function TableGridPicker({
  onPick,
  formatLabel,
}: {
  onPick: (rows: number, cols: number) => void;
  formatLabel: (rows: number, cols: number) => string;
}) {
  const [hover, setHover] = useState<{ rows: number; cols: number }>({
    rows: 3,
    cols: 3,
  });

  const cells: Array<{ r: number; c: number }> = [];
  for (let r = 1; r <= TABLE_GRID_ROWS; r++) {
    for (let c = 1; c <= TABLE_GRID_COLS; c++) {
      cells.push({ r, c });
    }
  }

  return (
    <Stack gap="xs" data-testid="presentation-table-grid-picker">
      <MyoxusText
        component="span"
        fallbackSlot="body-small"
        tone="secondary"
        typographySlot="caption"
        data-testid="presentation-table-grid-label"
      >
        {formatLabel(hover.rows, hover.cols)}
      </MyoxusText>
      <SimpleGrid cols={TABLE_GRID_COLS} spacing={4}>
        {cells.map(({ r, c }) => {
          const active = r <= hover.rows && c <= hover.cols;
          return (
            <IconButton
              key={`${r}x${c}`}
              size="small"
              variant={active ? "primary" : "secondary"}
              aria-label={formatLabel(r, c)}
              data-testid={`presentation-table-grid-${r}x${c}`}
              onMouseDown={keepEditorFocus}
              onMouseEnter={() => setHover({ rows: r, cols: c })}
              onClick={() => onPick(r, c)}
            >
              <ColorSwatch
                color={
                  active
                    ? "var(--myoxus-primary-color)"
                    : "var(--mantine-color-default)"
                }
                shape="rounded"
                size={14}
              />
            </IconButton>
          );
        })}
      </SimpleGrid>
    </Stack>
  );
}

function PresentationPptxExportButton({ disabled }: { disabled: boolean }) {
  const t = useI18n();
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const exportHandler = useExportPage(buttonRef);
  return (
    <IconButton
      ref={buttonRef}
      variant="plain"
      size="default"
      disabled={disabled}
      aria-label={t["com.myoxus.presentation.toolbar.export-pptx"]()}
      tooltip={t["com.myoxus.presentation.toolbar.export-pptx"]()}
      tooltipOptions={{ side: "bottom" }}
      data-testid="presentation-ribbon-export-pptx"
      onClick={(event) => {
        blurTarget(event);
        void exportHandler("pptx");
      }}
    >
      <ExportIcon />
    </IconButton>
  );
}

export interface PresentationAuthoringToolbarProps {
  editor: EditorHost | null;
  doc: Doc;
  readonly: boolean;
  /** Optional override for unit tests rendering outside a full Workspace DI scope. */
  presentationTemplates?: readonly WorkspacePresentationTemplateDescriptor[];
  /** Optional decoded payload loader override for unit tests. */
  loadTemplatePayload?: (
    template: WorkspacePresentationTemplateDescriptor,
  ) => Promise<PresentationTemplateApplyPayload>;
}

/**
 * Dedicated PowerPoint/Keynote-style two-row top authoring ribbon mounted above
 * the canvas viewport whenever the active document has `primaryMode === "presentation"`.
 *
 * - Row 1 (Primary): History, Format Painter, Slides & Deck Design/Background,
 *   Insert Studio (Text box, Quick Shapes gallery, interactive Table grid, Image),
 *   and right-pinned Deck Actions (Slides sidebar, Speaker Notes, Export .pptx, Present).
 * - Row 2 (Secondary): Typography (Font, Size, B/I/U/S, Text Color, Highlight,
 *   Clear Formatting), Paragraph & Lists (Bullets + 14 styles, Numbered, Checklist,
 *   Indent/Outdent, direct L/C/R Align, Shape Vertical Align), Object Style
 *   (Fill, Border/Line/Connector), and Arrange (Layer Order, Align/Distribute,
 *   Rotate 90°, Group/Ungroup, Lock, Duplicate, Delete).
 */
export function PresentationAuthoringToolbar({
  editor,
  doc,
  readonly,
  presentationTemplates: providedTemplates,
  loadTemplatePayload,
}: PresentationAuthoringToolbarProps) {
  const t = useI18n();
  const view = useServiceOptional(ViewService)?.view;
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const appSidebar = useServiceOptional(AppSidebarService)?.sidebar;
  const hasEditorService = Boolean(useServiceOptional(EditorService));
  const toolLayout = useLiveData(view?.toolLayout$);
  const contextPanelOpen = useLiveData(workbench?.contextPanelOpen$);

  const [slideMenuOpen, setSlideMenuOpen] = useState(false);
  const [designMenuOpen, setDesignMenuOpen] = useState(false);
  const [slideBgOpen, setSlideBgOpen] = useState(false);
  const [tablePickerOpen, setTablePickerOpen] = useState(false);
  const [textColorOpen, setTextColorOpen] = useState(false);
  const [highlightOpen, setHighlightOpen] = useState(false);
  const [listStyleOpen, setListStyleOpen] = useState(false);
  const [fillColorOpen, setFillColorOpen] = useState(false);
  const [borderOpen, setBorderOpen] = useState(false);

  const closeAllPopovers = useCallback(() => {
    setSlideMenuOpen(false);
    setDesignMenuOpen(false);
    setSlideBgOpen(false);
    setTablePickerOpen(false);
    setTextColorOpen(false);
    setHighlightOpen(false);
    setListStyleOpen(false);
    setFillColorOpen(false);
    setBorderOpen(false);
  }, []);

  const authoring = useMemo(
    () => new PresentationAuthoringController(null),
    [],
  );
  const frameController = useMemo(
    () =>
      new FrameNavigatorController(null, {
        fitPadding: FRAME_FIT_PADDING,
      }),
    [],
  );

  useEffect(() => {
    authoring.setHost(editor);
    frameController.setHost(editor);
  }, [authoring, editor, frameController]);

  useEffect(() => {
    return () => {
      authoring.dispose();
      frameController.setHost(null);
    };
  }, [authoring, frameController]);

  const state = useSyncExternalStore(
    authoring.subscribe,
    authoring.getSnapshot,
  );
  const frameState = useSyncExternalStore(
    frameController.subscribe,
    frameController.getSnapshot,
  );

  const effectiveReadonly = readonly || state.readonly;

  const {
    templates,
    activeTemplate,
    applyingAction,
    failedPreviewUrls,
    markPreviewFailed,
    handleAddSlideFromLayout,
    handleApplyDesign,
  } = usePresentationTemplates({
    controller: frameController,
    readonly: effectiveReadonly,
    deckTemplateId: frameState.deckMeta?.templateId,
    providedTemplates,
    loadTemplatePayload,
    onLayoutAdded: () => setSlideMenuOpen(false),
    onDesignApplied: () => setDesignMenuOpen(false),
  });

  // Auto-fit Slide 1 comfortably after initial editor mount/viewport hydration
  // so presentations open directly on a legible slide instead of an overview.
  const fittedDocRef = useRef<string | null>(null);
  const firstSlideId = state.slides[0]?.id ?? null;
  useEffect(() => {
    if (!editor || !firstSlideId || state.isPresentMode) return;
    if (fittedDocRef.current === doc.id) return;

    let cancelled = false;
    let attempts = 0;
    let rafId = 0;
    let settleTimer: ReturnType<typeof setTimeout> | null = null;

    const tryFit = () => {
      if (cancelled) return;
      if (authoring.fitSlide(firstSlideId, false)) {
        fittedDocRef.current = doc.id;
        settleTimer = setTimeout(() => {
          if (!cancelled && !authoring.getSnapshot().isPresentMode) {
            authoring.fitSlide(firstSlideId, false);
          }
        }, 160);
        return;
      }
      attempts += 1;
      if (attempts < 15) {
        rafId = requestAnimationFrame(tryFit);
      }
    };

    void editor.updateComplete.then(() => {
      if (!cancelled) {
        rafId = requestAnimationFrame(tryFit);
      }
    });
    return () => {
      cancelled = true;
      cancelAnimationFrame(rafId);
      if (settleTimer !== null) clearTimeout(settleTimer);
    };
  }, [authoring, doc.id, editor, firstSlideId, state.isPresentMode]);

  // Enter cinema Focus Mode (hiding sidebars) during slideshow playback and
  // restore the exact prior sidebar state + active slide fit when exiting.
  // Track `lastContextOpenBeforePresentRef` while NOT presenting so an early
  // `closeContextPanel()` from `EditorPresentationToolbar` on mount cannot mask
  // the user's pre-presentation right sidebar state.
  const enteredFocusForPresentRef = useRef(false);
  const lastContextOpenBeforePresentRef = useRef(false);
  const lastFramesOpenBeforePresentRef = useRef(false);
  const wasContextPanelOpenRef = useRef(false);
  const wasFramesOpenRef = useRef(false);
  const wasPresentModeRef = useRef(false);
  const isFramesOpenNow = Boolean(
    contextPanelOpen &&
    toolLayout &&
    toolLayout.visibleToolIds.includes("frame") &&
    !toolLayout.collapsedToolIds.includes("frame"),
  );
  if (!state.isPresentMode) {
    lastContextOpenBeforePresentRef.current = Boolean(contextPanelOpen);
    lastFramesOpenBeforePresentRef.current = isFramesOpenNow;
  }
  useEffect(() => {
    const wasPresent = wasPresentModeRef.current;
    wasPresentModeRef.current = state.isPresentMode;
    if (state.isPresentMode) {
      if (workbench && !workbench.focusMode$.value) {
        wasContextPanelOpenRef.current =
          wasContextPanelOpenRef.current ||
          lastContextOpenBeforePresentRef.current ||
          Boolean(workbench.contextPanelOpen$.value);
        wasFramesOpenRef.current =
          wasFramesOpenRef.current || lastFramesOpenBeforePresentRef.current;
        enteredFocusForPresentRef.current = true;
        workbench.toggleFocusMode(appSidebar);
      }
      return undefined;
    }
    if (enteredFocusForPresentRef.current && workbench) {
      enteredFocusForPresentRef.current = false;
      const shouldRestoreContext = wasContextPanelOpenRef.current;
      const shouldRestoreFrames = wasFramesOpenRef.current;
      wasContextPanelOpenRef.current = false;
      wasFramesOpenRef.current = false;
      if (workbench.focusMode$.value) {
        workbench.toggleFocusMode(appSidebar);
      }
      if (shouldRestoreFrames) {
        view?.showTransientTool("frame");
      }
      if (shouldRestoreContext) {
        workbench.openContextPanel();
      }
    }
    if (wasPresent) {
      const timer = setTimeout(() => {
        if (!authoring.getSnapshot().isPresentMode) {
          authoring.fitSlide(undefined, true);
        }
      }, 140);
      return () => clearTimeout(timer);
    }
    return undefined;
  }, [appSidebar, authoring, state.isPresentMode, view, workbench]);

  useEffect(() => {
    return () => {
      if (enteredFocusForPresentRef.current && workbench?.focusMode$.value) {
        enteredFocusForPresentRef.current = false;
        const shouldRestoreContext = wasContextPanelOpenRef.current;
        const shouldRestoreFrames = wasFramesOpenRef.current;
        wasContextPanelOpenRef.current = false;
        wasFramesOpenRef.current = false;
        workbench.toggleFocusMode(appSidebar);
        if (shouldRestoreFrames) {
          view?.showTransientTool("frame");
        }
        if (shouldRestoreContext) {
          workbench.openContextPanel();
        }
      }
    };
  }, [appSidebar, view, workbench]);

  // Allow Escape to cancel armed Format Painter cleanly.
  useEffect(() => {
    if (state.formatPainterMode === "off") return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        authoring.cancelFormatPainter();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [authoring, state.formatPainterMode]);

  const fontFamilies = useMemo(() => {
    try {
      const list = TextUtils.getFontFamilies();
      return list.length > 0 ? list : ["Inter", "Georgia", "Arial"];
    } catch {
      return ["Inter", "Georgia", "Arial"];
    }
  }, []);

  if (state.isPresentMode) {
    return null;
  }

  const hasSlides = state.slides.length > 0;
  const isFramesOpen = Boolean(
    contextPanelOpen &&
    toolLayout &&
    toolLayout.visibleToolIds.includes("frame") &&
    !toolLayout.collapsedToolIds.includes("frame"),
  );

  const toggleFramesPanel = () => {
    if (!view) return;
    if (isFramesOpen) {
      workbench?.closeContextPanel();
    } else {
      view.showTransientTool("frame");
      workbench?.openContextPanel();
    }
  };

  const enterPresentFromRibbon = (startSlideId?: string) => {
    wasContextPanelOpenRef.current = Boolean(
      workbench?.contextPanelOpen$.value,
    );
    wasFramesOpenRef.current = isFramesOpen;
    frameController.enterPresentationMode(startSlideId);
  };
  const openSpeakerNotes = () => {
    if (!view) return;
    authoring.selectActiveSlideFrame();
    view.showTransientTool("frame");
    workbench?.openContextPanel();
    setTimeout(() => {
      const notesField = document.querySelector<HTMLTextAreaElement>(
        '[data-testid="frame-panel-speaker-notes-input"], [data-testid="frame-panel-speaker-notes"] textarea',
      );
      notesField?.focus();
    }, 150);
  };

  const textDisabled = effectiveReadonly || !state.text.supported;
  const fillDisabled = effectiveReadonly || !state.style.supportsFill;
  const strokeDisabled = effectiveReadonly || !state.style.supportsStroke;
  const arrangeDisabled = effectiveReadonly || !state.canArrange;

  const quickShapes: readonly {
    kind: "shape";
    id: PresentationShapePreset;
    label: string;
    icon: ReactNode;
  }[] = [
    {
      kind: "shape",
      id: "rect",
      label: t["com.myoxus.editor.mermaid.shape-rect"](),
      icon: <SquareIcon />,
    },
    {
      kind: "shape",
      id: "roundedRect",
      label: t["com.myoxus.editor.toolbar.rounded-rectangle"](),
      icon: <RoundedRectangleIcon />,
    },
    {
      kind: "shape",
      id: "ellipse",
      label: t["com.myoxus.settings.editorSettings.edgeless.shape.ellipse"](),
      icon: <EllipseIcon />,
    },
    {
      kind: "shape",
      id: "triangle",
      label: t["com.myoxus.settings.editorSettings.edgeless.shape.triangle"](),
      icon: <TriangleIcon />,
    },
    {
      kind: "shape",
      id: "diamond",
      label: t["com.myoxus.settings.editorSettings.edgeless.shape.diamond"](),
      icon: <DiamondIcon />,
    },
  ];

  const quickConnectors: readonly {
    id: PresentationConnectorPreset;
    label: string;
    icon: ReactNode;
  }[] = [
    {
      id: "arrow",
      label: t["com.myoxus.editor.mermaid.option-arrow"](),
      icon: <ArrowRightBigIcon />,
    },
    {
      id: "line",
      label: t["com.myoxus.editor.mermaid.chart-line"](),
      icon: <StraightLineIcon />,
    },
  ];

  const bulletStyles: readonly { id: ListBulletStyle; label: string }[] = [
    { id: "disc", label: t["com.myoxus.editor.toolbar.list-style.disc"]() },
    { id: "circle", label: t["com.myoxus.editor.toolbar.list-style.circle"]() },
    { id: "square", label: t["com.myoxus.editor.toolbar.list-style.square"]() },
    {
      id: "hollow-square",
      label: t["com.myoxus.editor.toolbar.list-style.hollow-square"](),
    },
    {
      id: "diamond",
      label: t["com.myoxus.editor.toolbar.list-style.diamond"](),
    },
    { id: "arrow", label: t["com.myoxus.editor.toolbar.list-style.arrow"]() },
    { id: "check", label: t["com.myoxus.editor.toolbar.list-style.check"]() },
    { id: "dash", label: t["com.myoxus.editor.toolbar.list-style.dash"]() },
  ];

  const numberStyles: readonly { id: ListBulletStyle; label: string }[] = [
    {
      id: "decimal",
      label: t["com.myoxus.editor.toolbar.list-style.decimal"](),
    },
    {
      id: "decimal-paren",
      label: t["com.myoxus.editor.toolbar.list-style.decimal-paren"](),
    },
    {
      id: "upper-alpha",
      label: t["com.myoxus.editor.toolbar.list-style.upper-alpha"](),
    },
    {
      id: "lower-alpha",
      label: t["com.myoxus.editor.toolbar.list-style.lower-alpha"](),
    },
    {
      id: "upper-roman",
      label: t["com.myoxus.editor.toolbar.list-style.upper-roman"](),
    },
    {
      id: "lower-roman",
      label: t["com.myoxus.editor.toolbar.list-style.lower-roman"](),
    },
  ];

  const activeVerticalAlignIcon =
    state.text.verticalAlign === TextVerticalAlign.Top ? (
      <TextAlignTopIcon />
    ) : state.text.verticalAlign === TextVerticalAlign.Bottom ? (
      <TextAlignBottomIcon />
    ) : (
      <TextAlignMediumIcon />
    );

  const slideCounterText =
    hasSlides && state.activeSlideIndex >= 0
      ? `${state.activeSlideIndex + 1}/${state.slides.length}`
      : String(state.slides.length);

  return (
    <ToolbarRibbon
      role="toolbar"
      aria-label={t["com.myoxus.presentation.toolbar.label"]()}
      data-testid="presentation-authoring-toolbar"
    >
      {/* ══════════════════════════════════════════════════════════════════
          ROW 1: History, Slides & Design, Insert Studio & Quick Shapes,
                 plus Right-Pinned Deck Actions (Slides, Notes, PPTX, Present)
          ══════════════════════════════════════════════════════════════════ */}
      <ToolbarRibbonRow
        band="primary"
        data-testid="presentation-ribbon-row-primary"
      >
        <ToolbarScrollGroup>
          {!effectiveReadonly && (
            <>
              {/* ── History & Format Painter ─────────────────────────── */}
              <IconButton
                variant="plain"
                size="default"
                data-testid="presentation-ribbon-undo"
                aria-label={t["Undo"]()}
                tooltip={t["Undo"]()}
                disabled={!state.canUndo}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  authoring.undo();
                }}
                tooltipOptions={{ side: "bottom" }}
              >
                <UndoIcon />
              </IconButton>
              <IconButton
                variant="plain"
                size="default"
                data-testid="presentation-ribbon-redo"
                aria-label={t["com.myoxus.editor.keyboard.redo"]()}
                tooltip={t["com.myoxus.editor.keyboard.redo"]()}
                disabled={!state.canRedo}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  authoring.redo();
                }}
                tooltipOptions={{ side: "bottom" }}
              >
                <RedoIcon />
              </IconButton>
              <IconButton
                variant={
                  state.formatPainterMode === "locked"
                    ? "primary"
                    : state.formatPainterMode === "once"
                      ? "secondary"
                      : "plain"
                }
                size="default"
                data-testid="presentation-ribbon-format-painter"
                aria-label={t["com.myoxus.workbook.format-painter"]()}
                aria-pressed={state.formatPainterMode !== "off"}
                tooltip={t["com.myoxus.workbook.format-painter"]()}
                disabled={
                  state.formatPainterMode === "off" &&
                  !state.canPickFormatPainter
                }
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  if (state.formatPainterMode !== "off") {
                    authoring.cancelFormatPainter();
                  } else {
                    authoring.pickFormatPainter(false);
                  }
                }}
                onDoubleClick={(event) => {
                  blurTarget(event);
                  authoring.pickFormatPainter(true);
                }}
                tooltipOptions={{ side: "bottom" }}
              >
                <BrushIcon />
              </IconButton>

              <Divider orientation="vertical" />

              {/* ── Slides & Deck Design / Background ────────────────── */}
              <Popover
                opened={slideMenuOpen}
                onChange={setSlideMenuOpen}
                position="bottom-start"
                contentMeasure="reading"
                fitViewport
              >
                <PopoverTarget>
                  <Button
                    variant="secondary"
                    size="default"
                    prefix={<PlusIcon />}
                    suffix={<ChevronDownIcon />}
                    disabled={applyingAction}
                    data-testid="presentation-ribbon-slide-menu-trigger"
                    onMouseDown={keepEditorFocus}
                    onClick={(event) => {
                      blurTarget(event);
                      const next = !slideMenuOpen;
                      closeAllPopovers();
                      setSlideMenuOpen(next);
                    }}
                  >
                    {t["com.myoxus.presentation.toolbar.slide"]()}
                  </Button>
                </PopoverTarget>
                <PopoverContent>
                  <Stack
                    gap="sm"
                    data-testid="presentation-ribbon-slide-popover"
                  >
                    <Group gap="xs" wrap="wrap">
                      <Button
                        variant="secondary"
                        size="default"
                        prefix={<PlusIcon />}
                        disabled={applyingAction}
                        data-testid="presentation-ribbon-add-blank-slide"
                        onClick={() => {
                          frameController.createSlideFrame();
                          setSlideMenuOpen(false);
                        }}
                      >
                        {t["com.myoxus.sidebar.frame.add-slide"]()}
                      </Button>
                      <Button
                        variant="plain"
                        size="default"
                        prefix={<DuplicateIcon />}
                        disabled={!hasSlides || applyingAction}
                        data-testid="presentation-ribbon-duplicate-slide-menu"
                        onClick={() => {
                          authoring.duplicateActiveSlide();
                          setSlideMenuOpen(false);
                        }}
                      >
                        {t["com.myoxus.presentation.toolbar.duplicate-slide"]()}
                      </Button>
                      <Button
                        variant="plain"
                        size="default"
                        prefix={<DeleteIcon />}
                        disabled={state.slides.length <= 1 || applyingAction}
                        data-testid="presentation-ribbon-delete-slide-menu"
                        onClick={() => {
                          authoring.deleteActiveSlide();
                          setSlideMenuOpen(false);
                        }}
                      >
                        {t["com.myoxus.presentation.toolbar.delete-slide"]()}
                      </Button>
                    </Group>

                    {activeTemplate && activeTemplate.layouts.length > 0 && (
                      <>
                        <Divider />
                        <MyoxusText
                          component="span"
                          fallbackSlot="body-small"
                          tone="secondary"
                          typographySlot="caption"
                        >
                          {t["com.myoxus.sidebar.frame.layout-picker.title"]()}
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
                                  data-testid={`presentation-ribbon-layout-${layout.id}`}
                                  onClick={() =>
                                    void handleAddSlideFromLayout(
                                      activeTemplate,
                                      layout.id,
                                    )
                                  }
                                >
                                  <Stack gap="2xs">
                                    <MediaPreviewFrame
                                      aspectRatio="16 / 9"
                                      fit="cover"
                                    >
                                      {failedPreviewUrls.has(
                                        layout.previewUrl,
                                      ) ? (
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
                                    <MyoxusText
                                      truncate
                                      typographySlot="caption"
                                    >
                                      {layout.title}
                                    </MyoxusText>
                                  </Stack>
                                </Card>
                              ))}
                            </SimpleGrid>
                          </Scrollable.Viewport>
                          <Scrollable.Scrollbar />
                        </Scrollable.Root>
                      </>
                    )}
                  </Stack>
                </PopoverContent>
              </Popover>

              <IconButton
                variant="plain"
                size="default"
                data-testid="presentation-ribbon-duplicate-slide"
                aria-label={t[
                  "com.myoxus.presentation.toolbar.duplicate-slide"
                ]()}
                tooltip={t["com.myoxus.presentation.toolbar.duplicate-slide"]()}
                disabled={!hasSlides || applyingAction}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  authoring.duplicateActiveSlide();
                }}
                tooltipOptions={{ side: "bottom" }}
              >
                <DuplicateIcon />
              </IconButton>

              <IconButton
                variant="plain"
                size="default"
                data-testid="presentation-ribbon-delete-slide"
                aria-label={t["com.myoxus.presentation.toolbar.delete-slide"]()}
                tooltip={t["com.myoxus.presentation.toolbar.delete-slide"]()}
                disabled={state.slides.length <= 1 || applyingAction}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  authoring.deleteActiveSlide();
                }}
                tooltipOptions={{ side: "bottom" }}
              >
                <DeleteIcon />
              </IconButton>

              {templates.length > 0 && (
                <Popover
                  opened={designMenuOpen}
                  onChange={setDesignMenuOpen}
                  position="bottom-start"
                  contentMeasure="reading"
                  fitViewport
                >
                  <PopoverTarget>
                    <Button
                      variant={designMenuOpen ? "secondary" : "plain"}
                      size="default"
                      prefix={<PaletteIcon />}
                      suffix={<ChevronDownIcon />}
                      disabled={applyingAction}
                      data-testid="presentation-ribbon-design-trigger"
                      onMouseDown={keepEditorFocus}
                      onClick={(event) => {
                        blurTarget(event);
                        const next = !designMenuOpen;
                        closeAllPopovers();
                        setDesignMenuOpen(next);
                      }}
                    >
                      {t["com.myoxus.sidebar.frame.deck-design"]()}
                    </Button>
                  </PopoverTarget>
                  <PopoverContent>
                    <Stack
                      gap="sm"
                      data-testid="presentation-ribbon-design-popover"
                    >
                      <Stack gap="2xs">
                        <MyoxusText
                          component="span"
                          fallbackSlot="body-small"
                          tone="secondary"
                          typographySlot="caption"
                        >
                          {t["com.myoxus.sidebar.frame.deck-design.title"]()}
                        </MyoxusText>
                        <MyoxusText
                          component="span"
                          fallbackSlot="body-small"
                          tone="secondary"
                          typographySlot="caption"
                        >
                          {t["com.myoxus.sidebar.frame.deck-design.hint"]()}
                        </MyoxusText>
                      </Stack>
                      <Scrollable.Root>
                        <Scrollable.Viewport autosize maxHeight="selector">
                          <SimpleGrid cols={2} pe="xs">
                            {templates.map((template) => {
                              const isActive =
                                frameState.deckMeta?.templateId ===
                                  template.slug ||
                                frameState.deckMeta?.templateId ===
                                  template.templateId;
                              return (
                                <Card
                                  key={template.revisionId}
                                  component="button"
                                  type="button"
                                  disabled={applyingAction}
                                  interactive
                                  withBorder
                                  padding="sm"
                                  data-testid={`presentation-ribbon-design-${template.slug}`}
                                  onClick={() =>
                                    void handleApplyDesign(template)
                                  }
                                >
                                  <Stack gap="2xs">
                                    <MediaPreviewFrame
                                      aspectRatio="16 / 9"
                                      fit="cover"
                                    >
                                      {failedPreviewUrls.has(
                                        template.coverUrl,
                                      ) ? (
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
                                    <Group
                                      justify="space-between"
                                      align="center"
                                      wrap="nowrap"
                                    >
                                      <MyoxusText
                                        truncate
                                        typographySlot="caption"
                                      >
                                        {template.title}
                                      </MyoxusText>
                                      {isActive && (
                                        <Badge>
                                          {t["com.myoxus.common.active"]()}
                                        </Badge>
                                      )}
                                    </Group>
                                  </Stack>
                                </Card>
                              );
                            })}
                          </SimpleGrid>
                        </Scrollable.Viewport>
                        <Scrollable.Scrollbar />
                      </Scrollable.Root>
                    </Stack>
                  </PopoverContent>
                </Popover>
              )}

              <Popover
                opened={slideBgOpen}
                onChange={setSlideBgOpen}
                position="bottom-start"
                fitViewport
              >
                <PopoverTarget>
                  <Button
                    variant={slideBgOpen ? "secondary" : "plain"}
                    size="default"
                    prefix={
                      <ColorSwatch
                        color={state.activeSlideBackground ?? "#FFFFFF"}
                        outlineColor="var(--mantine-color-gray-5)"
                        shape="rounded"
                        size={14}
                      />
                    }
                    suffix={<ChevronDownIcon />}
                    disabled={!hasSlides}
                    aria-label={t[
                      "com.myoxus.presentation.toolbar.slide-background"
                    ]()}
                    tooltip={
                      slideBgOpen
                        ? undefined
                        : t[
                            "com.myoxus.presentation.toolbar.slide-background"
                          ]()
                    }
                    data-testid="presentation-ribbon-slide-bg"
                    onMouseDown={keepEditorFocus}
                    onClick={(event) => {
                      blurTarget(event);
                      const next = !slideBgOpen;
                      closeAllPopovers();
                      setSlideBgOpen(next);
                    }}
                  >
                    {t["com.myoxus.editor.keyboard.background"]()}
                  </Button>
                </PopoverTarget>
                <PopoverContent>
                  <Stack gap="xs" data-testid="presentation-slide-bg-popover">
                    <MyoxusText
                      component="span"
                      fallbackSlot="body-small"
                      tone="secondary"
                      typographySlot="caption"
                    >
                      {t["com.myoxus.presentation.toolbar.slide-background"]()}
                    </MyoxusText>
                    <ColorSwatchPicker
                      themeColors={state.deckPalette}
                      standardColors={PRESENTATION_SLIDE_BG_COLORS}
                      activeColor={state.activeSlideBackground}
                      onSelect={(hex) => {
                        authoring.setSlideBackground(hex);
                        setSlideBgOpen(false);
                      }}
                      themeTitle={t[
                        "com.myoxus.presentation.toolbar.theme-colors"
                      ]()}
                      standardTitle={t[
                        "com.myoxus.presentation.toolbar.standard-colors"
                      ]()}
                      testIdPrefix="presentation-slide-bg"
                    />
                  </Stack>
                </PopoverContent>
              </Popover>

              <Divider orientation="vertical" />

              {/* ── Insert Studio: Text Box, Quick Shapes Gallery, Table Grid, Image */}
              <Button
                variant="plain"
                size="default"
                prefix={<AddTextIcon />}
                data-testid="presentation-ribbon-insert-text"
                tooltip={t["com.myoxus.editor.toolbar.add-text"]()}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  authoring.insertTextBox(undefined, t["Text"]());
                }}
                tooltipOptions={{ side: "bottom" }}
              >
                {t["com.myoxus.presentation.toolbar.text-box"]()}
              </Button>

              <ToolbarQuickGroup data-testid="presentation-ribbon-quick-shapes">
                {quickShapes.map((entry) => (
                  <IconButton
                    key={entry.id}
                    variant="plain"
                    size="small"
                    aria-label={entry.label}
                    tooltip={entry.label}
                    tooltipOptions={{ side: "bottom" }}
                    data-testid={`presentation-ribbon-shape-${entry.id}`}
                    onMouseDown={keepEditorFocus}
                    onClick={(event) => {
                      blurTarget(event);
                      authoring.insertShape(entry.id);
                    }}
                  >
                    {entry.icon}
                  </IconButton>
                ))}
                <Divider orientation="vertical" />
                {quickConnectors.map((entry) => (
                  <IconButton
                    key={entry.id}
                    variant="plain"
                    size="small"
                    aria-label={entry.label}
                    tooltip={entry.label}
                    tooltipOptions={{ side: "bottom" }}
                    data-testid={`presentation-ribbon-connector-${entry.id}`}
                    onMouseDown={keepEditorFocus}
                    onClick={(event) => {
                      blurTarget(event);
                      authoring.insertConnector(entry.id);
                    }}
                  >
                    {entry.icon}
                  </IconButton>
                ))}
              </ToolbarQuickGroup>

              <Popover
                opened={tablePickerOpen}
                onChange={setTablePickerOpen}
                position="bottom-start"
                fitViewport
              >
                <PopoverTarget>
                  <Button
                    variant={tablePickerOpen ? "secondary" : "plain"}
                    size="default"
                    prefix={<TableIcon />}
                    suffix={<ChevronDownIcon />}
                    aria-label={t["com.myoxus.editor.slash.table"]()}
                    tooltip={
                      tablePickerOpen
                        ? undefined
                        : t["com.myoxus.editor.slash.table"]()
                    }
                    tooltipOptions={{ side: "bottom" }}
                    data-testid="presentation-ribbon-insert-table"
                    onMouseDown={keepEditorFocus}
                    onClick={(event) => {
                      blurTarget(event);
                      const next = !tablePickerOpen;
                      closeAllPopovers();
                      setTablePickerOpen(next);
                    }}
                  >
                    {t["com.myoxus.editor.slash.table"]()}
                  </Button>
                </PopoverTarget>
                <PopoverContent>
                  <TableGridPicker
                    formatLabel={(rows, columns) =>
                      t["com.myoxus.presentation.toolbar.insert-table-size"]({
                        rows: String(rows),
                        columns: String(columns),
                      })
                    }
                    onPick={(rows, cols) => {
                      authoring.insertTable(rows, cols);
                      setTablePickerOpen(false);
                    }}
                  />
                </PopoverContent>
              </Popover>

              <Button
                variant="plain"
                size="default"
                prefix={<ImageIcon />}
                data-testid="presentation-ribbon-insert-image"
                tooltip={t["Image"]()}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  void authoring.insertImage();
                }}
                tooltipOptions={{ side: "bottom" }}
              >
                {t["Image"]()}
              </Button>
            </>
          )}
        </ToolbarScrollGroup>

        {/* ── Right-Pinned Primary Deck Actions ──────────────────────── */}
        <Divider orientation="vertical" />
        <Group gap="2xs" wrap="nowrap">
          {view && (
            <>
              <Button
                variant={isFramesOpen ? "secondary" : "plain"}
                size="default"
                prefix={<FrameIcon />}
                aria-pressed={isFramesOpen}
                aria-label={t["com.myoxus.sidebar.tab.frames"]()}
                tooltip={t["com.myoxus.sidebar.tab.frames"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid="presentation-ribbon-slides-toggle"
                onClick={(event) => {
                  blurTarget(event);
                  toggleFramesPanel();
                }}
              >
                {slideCounterText}
              </Button>
              <IconButton
                variant="plain"
                size="default"
                aria-label={t["com.myoxus.sidebar.frame.speaker-notes"]()}
                tooltip={t["com.myoxus.sidebar.frame.speaker-notes"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid="presentation-ribbon-notes-toggle"
                onClick={(event) => {
                  blurTarget(event);
                  openSpeakerNotes();
                }}
              >
                <MessageSquareTextIcon />
              </IconButton>
            </>
          )}
          {hasEditorService && (
            <PresentationPptxExportButton disabled={!hasSlides} />
          )}
          <Group gap={2} wrap="nowrap">
            <Button
              variant="primary"
              size="default"
              prefix={<PlayIcon />}
              disabled={!hasSlides}
              tooltip={
                hasSlides
                  ? undefined
                  : t["com.myoxus.editor.presentation.no-frame-toast"]()
              }
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-present"
              onClick={() =>
                enterPresentFromRibbon(state.activeSlideId ?? undefined)
              }
            >
              {t["com.myoxus.editor.presentation.present"]()}
            </Button>
            <Menu
              contentOptions={{ align: "end" }}
              items={
                <>
                  <MenuItem
                    prefixIcon={<PlayIcon />}
                    data-testid="presentation-ribbon-present-from-start"
                    onClick={() => enterPresentFromRibbon(state.slides[0]?.id)}
                  >
                    {t["com.myoxus.presentation.toolbar.present-from-start"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<PlayIcon />}
                    data-testid="presentation-ribbon-present-from-current"
                    onClick={() =>
                      enterPresentFromRibbon(state.activeSlideId ?? undefined)
                    }
                  >
                    {t["com.myoxus.sidebar.frame.present-from-slide"]()}
                  </MenuItem>
                </>
              }
            >
              <IconButton
                variant="primary"
                size="default"
                disabled={!hasSlides}
                aria-label={t[
                  "com.myoxus.presentation.toolbar.present-from-start"
                ]()}
                data-testid="presentation-ribbon-present-menu"
              >
                <ChevronDownIcon />
              </IconButton>
            </Menu>
          </Group>
        </Group>
      </ToolbarRibbonRow>

      {/* ══════════════════════════════════════════════════════════════════
          ROW 2: Typography, Paragraph & Lists, Object Style, and Arrange
          ══════════════════════════════════════════════════════════════════ */}
      {!effectiveReadonly && (
        <ToolbarRibbonRow
          band="secondary"
          data-testid="presentation-ribbon-row-formatting"
        >
          <ToolbarScrollGroup>
            {/* ── Typography: Font, Size, B/I/U/S, Color, Highlight, Clear */}
            <Menu
              contentOptions={{ align: "start" }}
              items={
                <MenuScrollableSection>
                  {fontFamilies.map((family) => {
                    const active = state.text.fontFamily === family;
                    return (
                      <MenuItem
                        key={family}
                        suffixIcon={active ? <CheckIcon /> : undefined}
                        data-testid={`presentation-ribbon-font-${family}`}
                        onClick={() => authoring.setFontFamily(family)}
                      >
                        {family}
                      </MenuItem>
                    );
                  })}
                </MenuScrollableSection>
              }
            >
              <Button
                variant="plain"
                size="default"
                suffix={<ChevronDownIcon />}
                disabled={textDisabled}
                aria-label={t["com.myoxus.editor.toolbar.font"]()}
                tooltip={t["com.myoxus.editor.toolbar.font"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid="presentation-ribbon-font-family"
                onMouseDown={keepEditorFocus}
              >
                <MyoxusText
                  component="span"
                  truncate
                  maw={88}
                  fallbackSlot="body-small"
                >
                  {state.text.fontFamily}
                </MyoxusText>
              </Button>
            </Menu>

            <IconButton
              variant="plain"
              size="default"
              data-testid="presentation-ribbon-font-size-dec"
              aria-label={t["com.myoxus.workbook.decrease-font-size"]()}
              tooltip={t["com.myoxus.workbook.decrease-font-size"]()}
              disabled={textDisabled}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.stepFontSize(-1);
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <MinusIcon />
            </IconButton>

            <Menu
              contentOptions={{ align: "start" }}
              items={
                <MenuScrollableSection>
                  {PRESENTATION_FONT_SIZES.map((size) => {
                    const active = state.text.fontSize === size;
                    return (
                      <MenuItem
                        key={size}
                        suffixIcon={active ? <CheckIcon /> : undefined}
                        data-testid={`presentation-ribbon-font-size-${size}`}
                        onClick={() => authoring.setFontSize(size)}
                      >
                        {size}
                      </MenuItem>
                    );
                  })}
                </MenuScrollableSection>
              }
            >
              <Button
                variant="plain"
                size="default"
                suffix={<ChevronDownIcon />}
                disabled={textDisabled}
                aria-label={t["com.myoxus.editor.toolbar.font-size"]()}
                tooltip={t["com.myoxus.editor.toolbar.font-size"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid="presentation-ribbon-font-size"
                onMouseDown={keepEditorFocus}
              >
                {state.text.fontSize ?? "—"}
              </Button>
            </Menu>

            <IconButton
              variant="plain"
              size="default"
              data-testid="presentation-ribbon-font-size-inc"
              aria-label={t["com.myoxus.workbook.increase-font-size"]()}
              tooltip={t["com.myoxus.workbook.increase-font-size"]()}
              disabled={textDisabled}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.stepFontSize(1);
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <PlusIcon />
            </IconButton>

            <IconButton
              variant={state.text.bold ? "secondary" : "plain"}
              size="default"
              data-testid="presentation-ribbon-bold"
              aria-label={t["Bold"]()}
              aria-pressed={state.text.bold}
              tooltip={t["Bold"]()}
              disabled={textDisabled}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.toggleBold();
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <BoldIcon />
            </IconButton>
            <IconButton
              variant={state.text.italic ? "secondary" : "plain"}
              size="default"
              data-testid="presentation-ribbon-italic"
              aria-label={t["com.myoxus.editor.keyboard.italic"]()}
              aria-pressed={state.text.italic}
              tooltip={t["com.myoxus.editor.keyboard.italic"]()}
              disabled={textDisabled}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.toggleItalic();
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <ItalicIcon />
            </IconButton>
            <IconButton
              variant={state.text.underline ? "secondary" : "plain"}
              size="default"
              data-testid="presentation-ribbon-underline"
              aria-label={t["com.myoxus.editor.keyboard.underline"]()}
              aria-pressed={state.text.underline}
              tooltip={t["com.myoxus.editor.keyboard.underline"]()}
              disabled={textDisabled}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.toggleUnderline();
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <UnderLineIcon />
            </IconButton>
            <IconButton
              variant={state.text.strike ? "secondary" : "plain"}
              size="default"
              data-testid="presentation-ribbon-strike"
              aria-label={t["com.myoxus.keyboardShortcuts.strikethrough"]()}
              aria-pressed={state.text.strike}
              tooltip={t["com.myoxus.keyboardShortcuts.strikethrough"]()}
              disabled={textDisabled}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.toggleStrike();
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <StrikeThroughIcon />
            </IconButton>

            <Popover
              opened={textColorOpen}
              onChange={setTextColorOpen}
              position="bottom-start"
              fitViewport
            >
              <PopoverTarget>
                <Button
                  variant={textColorOpen ? "secondary" : "plain"}
                  size="default"
                  prefix={<TextColorIcon />}
                  suffix={
                    state.text.textColor ? (
                      <ColorSwatch
                        color={state.text.textColor}
                        outlineColor="var(--mantine-color-gray-5)"
                        shape="circle"
                        size={12}
                      />
                    ) : (
                      <ChevronDownIcon />
                    )
                  }
                  disabled={textDisabled}
                  aria-label={t["com.myoxus.editor.toolbar.text-color"]()}
                  tooltip={
                    textColorOpen
                      ? undefined
                      : t["com.myoxus.editor.toolbar.text-color"]()
                  }
                  data-testid="presentation-ribbon-text-color"
                  onMouseDown={keepEditorFocus}
                  onClick={(event) => {
                    blurTarget(event);
                    const next = !textColorOpen;
                    closeAllPopovers();
                    setTextColorOpen(next);
                  }}
                />
              </PopoverTarget>
              <PopoverContent>
                <ColorSwatchPicker
                  themeColors={state.deckPalette}
                  standardColors={PRESENTATION_STANDARD_COLORS}
                  activeColor={state.text.textColor}
                  onSelect={(hex) => {
                    authoring.setTextColor(hex);
                    setTextColorOpen(false);
                  }}
                  themeTitle={t[
                    "com.myoxus.presentation.toolbar.theme-colors"
                  ]()}
                  standardTitle={t[
                    "com.myoxus.presentation.toolbar.standard-colors"
                  ]()}
                  testIdPrefix="presentation-text-color"
                />
              </PopoverContent>
            </Popover>

            <Popover
              opened={highlightOpen}
              onChange={setHighlightOpen}
              position="bottom-start"
              fitViewport
            >
              <PopoverTarget>
                <Button
                  variant={highlightOpen ? "secondary" : "plain"}
                  size="default"
                  prefix={<HighLightLinearIcon />}
                  suffix={
                    state.text.highlightColor ? (
                      <ColorSwatch
                        color={state.text.highlightColor}
                        outlineColor="var(--mantine-color-gray-5)"
                        shape="circle"
                        size={12}
                      />
                    ) : (
                      <ChevronDownIcon />
                    )
                  }
                  disabled={textDisabled || !state.text.supportsList}
                  aria-label={t["com.myoxus.editor.toolbar.text-marker"]()}
                  tooltip={
                    highlightOpen
                      ? undefined
                      : t["com.myoxus.editor.toolbar.text-marker"]()
                  }
                  data-testid="presentation-ribbon-text-highlight"
                  onMouseDown={keepEditorFocus}
                  onClick={(event) => {
                    blurTarget(event);
                    const next = !highlightOpen;
                    closeAllPopovers();
                    setHighlightOpen(next);
                  }}
                />
              </PopoverTarget>
              <PopoverContent>
                <ColorSwatchPicker
                  themeColors={[]}
                  standardColors={PRESENTATION_HIGHLIGHT_COLORS}
                  activeColor={state.text.highlightColor}
                  columns={4}
                  onSelect={(hex) => {
                    authoring.setTextHighlight(hex);
                    setHighlightOpen(false);
                  }}
                  onClear={() => {
                    authoring.setTextHighlight(null);
                    setHighlightOpen(false);
                  }}
                  clearLabel={t[
                    "com.myoxus.editor.toolbar.remove-text-marker"
                  ]()}
                  themeTitle=""
                  standardTitle={t["com.myoxus.editor.toolbar.text-marker"]()}
                  testIdPrefix="presentation-highlight"
                />
              </PopoverContent>
            </Popover>

            <IconButton
              variant="plain"
              size="default"
              data-testid="presentation-ribbon-clear-formatting"
              aria-label={t[
                "com.myoxus.presentation.toolbar.clear-formatting"
              ]()}
              tooltip={t["com.myoxus.presentation.toolbar.clear-formatting"]()}
              disabled={textDisabled}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.clearFormatting();
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <EraserIcon />
            </IconButton>

            <Divider orientation="vertical" />

            {/* ── Paragraph: Lists, Styles, Indent & Direct L/C/R Align ── */}
            <Group gap={0} wrap="nowrap">
              <IconButton
                variant={
                  state.text.listType === "bulleted" ? "secondary" : "plain"
                }
                size="default"
                data-testid="presentation-ribbon-bullet-list"
                aria-label={t["com.myoxus.editor.slash.bulleted-list"]()}
                aria-pressed={state.text.listType === "bulleted"}
                tooltip={t["com.myoxus.editor.slash.bulleted-list"]()}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  authoring.toggleList(
                    "bulleted",
                    t[
                      "com.myoxus.presentation.toolbar.list-item-placeholder"
                    ](),
                  );
                }}
                tooltipOptions={{ side: "bottom" }}
              >
                <BulletedListIcon />
              </IconButton>
              <Popover
                opened={listStyleOpen}
                onChange={setListStyleOpen}
                position="bottom-start"
                fitViewport
              >
                <PopoverTarget>
                  <IconButton
                    variant={listStyleOpen ? "secondary" : "plain"}
                    size="small"
                    aria-label={t["com.myoxus.editor.toolbar.list-style"]()}
                    tooltip={
                      listStyleOpen
                        ? undefined
                        : t["com.myoxus.editor.toolbar.list-style"]()
                    }
                    tooltipOptions={{ side: "bottom" }}
                    data-testid="presentation-ribbon-list-style-menu"
                    onMouseDown={keepEditorFocus}
                    onClick={(event) => {
                      blurTarget(event);
                      const next = !listStyleOpen;
                      closeAllPopovers();
                      setListStyleOpen(next);
                    }}
                  >
                    <ChevronDownIcon />
                  </IconButton>
                </PopoverTarget>
                <PopoverContent>
                  <SimpleGrid
                    cols={2}
                    spacing="md"
                    data-testid="presentation-list-style-gallery"
                  >
                    <Stack gap="2xs">
                      <MyoxusText
                        component="span"
                        fallbackSlot="body-small"
                        tone="secondary"
                        typographySlot="caption"
                      >
                        {t["com.myoxus.editor.slash.bulleted-list"]()}
                      </MyoxusText>
                      {bulletStyles.map((entry) => {
                        const active = state.text.bulletStyle === entry.id;
                        return (
                          <Button
                            key={entry.id}
                            variant={active ? "secondary" : "plain"}
                            size="default"
                            block
                            justifyContent="flex-start"
                            suffix={active ? <CheckIcon /> : undefined}
                            data-testid={`presentation-list-style-${entry.id}`}
                            onMouseDown={keepEditorFocus}
                            onClick={() => {
                              authoring.setListBulletStyle(entry.id);
                              setListStyleOpen(false);
                            }}
                          >
                            {entry.label}
                          </Button>
                        );
                      })}
                    </Stack>
                    <Stack gap="2xs">
                      <MyoxusText
                        component="span"
                        fallbackSlot="body-small"
                        tone="secondary"
                        typographySlot="caption"
                      >
                        {t["com.myoxus.editor.slash.numbered-list"]()}
                      </MyoxusText>
                      {numberStyles.map((entry) => {
                        const active = state.text.bulletStyle === entry.id;
                        return (
                          <Button
                            key={entry.id}
                            variant={active ? "secondary" : "plain"}
                            size="default"
                            block
                            justifyContent="flex-start"
                            suffix={active ? <CheckIcon /> : undefined}
                            data-testid={`presentation-list-style-${entry.id}`}
                            onMouseDown={keepEditorFocus}
                            onClick={() => {
                              authoring.setListBulletStyle(entry.id);
                              setListStyleOpen(false);
                            }}
                          >
                            {entry.label}
                          </Button>
                        );
                      })}
                    </Stack>
                  </SimpleGrid>
                </PopoverContent>
              </Popover>
            </Group>

            <IconButton
              variant={
                state.text.listType === "numbered" ? "secondary" : "plain"
              }
              size="default"
              data-testid="presentation-ribbon-numbered-list"
              aria-label={t["com.myoxus.editor.slash.numbered-list"]()}
              aria-pressed={state.text.listType === "numbered"}
              tooltip={t["com.myoxus.editor.slash.numbered-list"]()}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.toggleList(
                  "numbered",
                  t["com.myoxus.presentation.toolbar.list-item-placeholder"](),
                );
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <NumberedListIcon />
            </IconButton>

            <IconButton
              variant={state.text.listType === "todo" ? "secondary" : "plain"}
              size="default"
              data-testid="presentation-ribbon-todo-list"
              aria-label={t["com.myoxus.editor.slash.todo-list"]()}
              aria-pressed={state.text.listType === "todo"}
              tooltip={t["com.myoxus.editor.slash.todo-list"]()}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.toggleList(
                  "todo",
                  t["com.myoxus.presentation.toolbar.list-item-placeholder"](),
                );
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <ListChecksIcon />
            </IconButton>

            <IconButton
              variant="plain"
              size="default"
              data-testid="presentation-ribbon-outdent"
              aria-label={t["com.myoxus.keyboardShortcuts.reduceIndent"]()}
              tooltip={t["com.myoxus.keyboardShortcuts.reduceIndent"]()}
              disabled={textDisabled || !state.text.canIndent}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.outdent();
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <MoveLeftIcon />
            </IconButton>
            <IconButton
              variant="plain"
              size="default"
              data-testid="presentation-ribbon-indent"
              aria-label={t["com.myoxus.keyboardShortcuts.increaseIndent"]()}
              tooltip={t["com.myoxus.keyboardShortcuts.increaseIndent"]()}
              disabled={textDisabled || !state.text.canIndent}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.indent();
              }}
              tooltipOptions={{ side: "bottom" }}
            >
              <MoveRightIcon />
            </IconButton>

            <Divider orientation="vertical" />

            {/* ── Direct 1-Click Text Alignment (Left / Center / Right) + Vertical */}
            <IconButton
              variant={
                !textDisabled && state.text.textAlign === TextAlign.Left
                  ? "secondary"
                  : "plain"
              }
              size="default"
              disabled={textDisabled}
              aria-label={t["com.myoxus.editor.toolbar.align-left"]()}
              aria-pressed={
                !textDisabled && state.text.textAlign === TextAlign.Left
              }
              tooltip={t["com.myoxus.editor.toolbar.align-left"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-text-align-left"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.setTextAlign(TextAlign.Left);
              }}
            >
              <TextAlignLeftIcon />
            </IconButton>
            <IconButton
              variant={
                !textDisabled && state.text.textAlign === TextAlign.Center
                  ? "secondary"
                  : "plain"
              }
              size="default"
              disabled={textDisabled}
              aria-label={t["com.myoxus.editor.toolbar.align-center"]()}
              aria-pressed={
                !textDisabled && state.text.textAlign === TextAlign.Center
              }
              tooltip={t["com.myoxus.editor.toolbar.align-center"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-text-align-center"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.setTextAlign(TextAlign.Center);
              }}
            >
              <TextAlignCenterIcon />
            </IconButton>
            <IconButton
              variant={
                !textDisabled && state.text.textAlign === TextAlign.Right
                  ? "secondary"
                  : "plain"
              }
              size="default"
              disabled={textDisabled}
              aria-label={t["com.myoxus.editor.toolbar.align-right"]()}
              aria-pressed={
                !textDisabled && state.text.textAlign === TextAlign.Right
              }
              tooltip={t["com.myoxus.editor.toolbar.align-right"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-text-align-right"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.setTextAlign(TextAlign.Right);
              }}
            >
              <TextAlignRightIcon />
            </IconButton>

            <Menu
              contentOptions={{ align: "start" }}
              items={
                <>
                  <MenuItem
                    prefixIcon={<TextAlignTopIcon />}
                    suffixIcon={
                      state.text.verticalAlign === TextVerticalAlign.Top ? (
                        <CheckIcon />
                      ) : undefined
                    }
                    data-testid="presentation-valign-top"
                    onClick={() =>
                      authoring.setTextVerticalAlign(TextVerticalAlign.Top)
                    }
                  >
                    {t["com.myoxus.editor.align.top"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<TextAlignMediumIcon />}
                    suffixIcon={
                      state.text.verticalAlign === TextVerticalAlign.Center ? (
                        <CheckIcon />
                      ) : undefined
                    }
                    data-testid="presentation-valign-middle"
                    onClick={() =>
                      authoring.setTextVerticalAlign(TextVerticalAlign.Center)
                    }
                  >
                    {t["com.myoxus.workbook.align-middle"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<TextAlignBottomIcon />}
                    suffixIcon={
                      state.text.verticalAlign === TextVerticalAlign.Bottom ? (
                        <CheckIcon />
                      ) : undefined
                    }
                    data-testid="presentation-valign-bottom"
                    onClick={() =>
                      authoring.setTextVerticalAlign(TextVerticalAlign.Bottom)
                    }
                  >
                    {t["com.myoxus.editor.align.bottom"]()}
                  </MenuItem>
                </>
              }
            >
              <Button
                variant="plain"
                size="default"
                prefix={activeVerticalAlignIcon}
                suffix={<ChevronDownIcon />}
                disabled={
                  effectiveReadonly || !state.text.supportsVerticalAlign
                }
                aria-label={t["com.myoxus.workbook.vertical-alignment"]()}
                tooltip={t["com.myoxus.workbook.vertical-alignment"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid="presentation-ribbon-vertical-align"
                onMouseDown={keepEditorFocus}
              />
            </Menu>

            <Divider orientation="vertical" />

            {/* ── Shape Fill, Border & Connector Styling ─────────────── */}
            <Popover
              opened={fillColorOpen}
              onChange={setFillColorOpen}
              position="bottom-start"
              fitViewport
            >
              <PopoverTarget>
                <Button
                  variant={fillColorOpen ? "secondary" : "plain"}
                  size="default"
                  prefix={
                    state.style.fillColor ? (
                      <ColorSwatch
                        color={state.style.fillColor}
                        outlineColor="var(--mantine-color-gray-5)"
                        shape="rounded"
                        size={16}
                      />
                    ) : (
                      <ColorPanelIcon />
                    )
                  }
                  suffix={<ChevronDownIcon />}
                  disabled={fillDisabled}
                  aria-label={t[
                    "com.myoxus.settings.editorSettings.edgeless.shape.fill-color"
                  ]()}
                  tooltip={
                    fillColorOpen
                      ? undefined
                      : t[
                          "com.myoxus.settings.editorSettings.edgeless.shape.fill-color"
                        ]()
                  }
                  data-testid="presentation-ribbon-fill-color"
                  onMouseDown={keepEditorFocus}
                  onClick={(event) => {
                    blurTarget(event);
                    const next = !fillColorOpen;
                    closeAllPopovers();
                    setFillColorOpen(next);
                  }}
                />
              </PopoverTarget>
              <PopoverContent>
                <ColorSwatchPicker
                  themeColors={state.deckPalette}
                  standardColors={PRESENTATION_STANDARD_COLORS}
                  activeColor={state.style.fillColor}
                  onSelect={(hex) => {
                    authoring.setFillColor(hex);
                    setFillColorOpen(false);
                  }}
                  onClear={() => {
                    authoring.setFillColor(null);
                    setFillColorOpen(false);
                  }}
                  clearLabel={t["com.myoxus.workbook.no-fill"]()}
                  themeTitle={t[
                    "com.myoxus.presentation.toolbar.theme-colors"
                  ]()}
                  standardTitle={t[
                    "com.myoxus.presentation.toolbar.standard-colors"
                  ]()}
                  testIdPrefix="presentation-fill-color"
                />
              </PopoverContent>
            </Popover>

            <Popover
              opened={borderOpen}
              onChange={setBorderOpen}
              position="bottom-start"
              fitViewport
            >
              <PopoverTarget>
                <Button
                  variant={borderOpen ? "secondary" : "plain"}
                  size="default"
                  prefix={<LineStyleIcon />}
                  suffix={
                    state.style.strokeColor ? (
                      <ColorSwatch
                        color={state.style.strokeColor}
                        outlineColor="var(--mantine-color-gray-5)"
                        shape="circle"
                        size={12}
                      />
                    ) : (
                      <ChevronDownIcon />
                    )
                  }
                  disabled={strokeDisabled}
                  aria-label={t[
                    "com.myoxus.settings.editorSettings.edgeless.shape.border-color"
                  ]()}
                  tooltip={
                    borderOpen
                      ? undefined
                      : t[
                          "com.myoxus.settings.editorSettings.edgeless.shape.border-color"
                        ]()
                  }
                  data-testid="presentation-ribbon-border"
                  onMouseDown={keepEditorFocus}
                  onClick={(event) => {
                    blurTarget(event);
                    const next = !borderOpen;
                    closeAllPopovers();
                    setBorderOpen(next);
                  }}
                />
              </PopoverTarget>
              <PopoverContent>
                <Stack gap="sm" data-testid="presentation-border-popover">
                  <ColorSwatchPicker
                    themeColors={state.deckPalette}
                    standardColors={PRESENTATION_STANDARD_COLORS}
                    activeColor={state.style.strokeColor}
                    onSelect={(hex) => authoring.setStrokeColor(hex)}
                    onClear={() => authoring.setStrokeColor(null)}
                    clearLabel={t["com.myoxus.workbook.border-none"]()}
                    themeTitle={t[
                      "com.myoxus.presentation.toolbar.theme-colors"
                    ]()}
                    standardTitle={t[
                      "com.myoxus.presentation.toolbar.standard-colors"
                    ]()}
                    testIdPrefix="presentation-border-color"
                  />
                  <Divider />
                  <Stack gap="2xs">
                    <MyoxusText
                      component="span"
                      fallbackSlot="body-small"
                      tone="secondary"
                      typographySlot="caption"
                    >
                      {t[
                        "com.myoxus.settings.editorSettings.edgeless.shape.border-thickness"
                      ]()}
                    </MyoxusText>
                    <Group gap="2xs">
                      {PRESENTATION_STROKE_WIDTHS.map((w) => (
                        <Button
                          key={w}
                          size="default"
                          variant={
                            state.style.strokeWidth === w
                              ? "secondary"
                              : "plain"
                          }
                          data-testid={`presentation-border-width-${w}`}
                          onMouseDown={keepEditorFocus}
                          onClick={() => authoring.setStrokeWidth(w)}
                        >
                          {`${w}px`}
                        </Button>
                      ))}
                    </Group>
                  </Stack>
                  <Stack gap="2xs">
                    <MyoxusText
                      component="span"
                      fallbackSlot="body-small"
                      tone="secondary"
                      typographySlot="caption"
                    >
                      {t[
                        "com.myoxus.settings.editorSettings.edgeless.shape.border-style"
                      ]()}
                    </MyoxusText>
                    <Group gap="2xs">
                      <Button
                        size="default"
                        variant={
                          state.style.strokeStyle === StrokeStyle.Solid
                            ? "secondary"
                            : "plain"
                        }
                        data-testid="presentation-border-style-solid"
                        onMouseDown={keepEditorFocus}
                        onClick={() =>
                          authoring.setStrokeStyle(StrokeStyle.Solid)
                        }
                      >
                        {t[
                          "com.myoxus.settings.editorSettings.edgeless.note.border.solid"
                        ]()}
                      </Button>
                      <Button
                        size="default"
                        variant={
                          state.style.strokeStyle === StrokeStyle.Dash
                            ? "secondary"
                            : "plain"
                        }
                        data-testid="presentation-border-style-dash"
                        onMouseDown={keepEditorFocus}
                        onClick={() =>
                          authoring.setStrokeStyle(StrokeStyle.Dash)
                        }
                      >
                        {t[
                          "com.myoxus.settings.editorSettings.edgeless.note.border.dash"
                        ]()}
                      </Button>
                    </Group>
                  </Stack>
                  {state.style.isConnector && (
                    <>
                      <Divider />
                      <Stack gap="2xs">
                        <MyoxusText
                          component="span"
                          fallbackSlot="body-small"
                          tone="secondary"
                          typographySlot="caption"
                        >
                          {t["com.myoxus.editor.toolbar.connector-shape"]()}
                        </MyoxusText>
                        <Group gap="2xs">
                          <IconButton
                            size="default"
                            variant={
                              state.style.connectorMode ===
                              ConnectorMode.Straight
                                ? "secondary"
                                : "plain"
                            }
                            aria-label={t[
                              "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.straight"
                            ]()}
                            tooltip={t[
                              "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.straight"
                            ]()}
                            data-testid="presentation-connector-mode-straight"
                            onMouseDown={keepEditorFocus}
                            onClick={() =>
                              authoring.setConnectorMode(ConnectorMode.Straight)
                            }
                          >
                            <StraightLineIcon />
                          </IconButton>
                          <IconButton
                            size="default"
                            variant={
                              state.style.connectorMode ===
                              ConnectorMode.Orthogonal
                                ? "secondary"
                                : "plain"
                            }
                            aria-label={t[
                              "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.elbowed"
                            ]()}
                            tooltip={t[
                              "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.elbowed"
                            ]()}
                            data-testid="presentation-connector-mode-elbowed"
                            onMouseDown={keepEditorFocus}
                            onClick={() =>
                              authoring.setConnectorMode(
                                ConnectorMode.Orthogonal,
                              )
                            }
                          >
                            <ElbowedLineIcon />
                          </IconButton>
                          <IconButton
                            size="default"
                            variant={
                              state.style.connectorMode === ConnectorMode.Curve
                                ? "secondary"
                                : "plain"
                            }
                            aria-label={t[
                              "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.curve"
                            ]()}
                            tooltip={t[
                              "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.curve"
                            ]()}
                            data-testid="presentation-connector-mode-curve"
                            onMouseDown={keepEditorFocus}
                            onClick={() =>
                              authoring.setConnectorMode(ConnectorMode.Curve)
                            }
                          >
                            <CurveLineIcon />
                          </IconButton>
                          <Divider orientation="vertical" />
                          <Button
                            size="default"
                            variant={
                              state.style.rearEndpointStyle !== PointStyle.None
                                ? "secondary"
                                : "plain"
                            }
                            prefix={<ArrowRightBigIcon />}
                            data-testid="presentation-connector-arrow-toggle"
                            onMouseDown={keepEditorFocus}
                            onClick={authoring.toggleConnectorArrow}
                          >
                            {t["com.myoxus.editor.mermaid.option-arrow"]()}
                          </Button>
                          <IconButton
                            size="default"
                            variant="plain"
                            aria-label={t[
                              "com.myoxus.editor.toolbar.flip-direction"
                            ]()}
                            tooltip={t[
                              "com.myoxus.editor.toolbar.flip-direction"
                            ]()}
                            data-testid="presentation-connector-flip"
                            onMouseDown={keepEditorFocus}
                            onClick={authoring.flipConnector}
                          >
                            <FlipDirectionIcon />
                          </IconButton>
                        </Group>
                      </Stack>
                    </>
                  )}
                </Stack>
              </PopoverContent>
            </Popover>

            <Divider orientation="vertical" />

            {/* ── Arrange: Order, Align/Distribute, Rotate, Group, Lock, Dup, Del */}
            <Menu
              contentOptions={{ align: "start" }}
              items={
                <>
                  <MenuItem
                    prefixIcon={<ArrowUpBigTopIcon />}
                    data-testid="presentation-arrange-front"
                    onClick={() => authoring.reorder("front")}
                  >
                    {t["com.myoxus.editor.toolbar.bring-to-front"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<ArrowUpBigIcon />}
                    data-testid="presentation-arrange-forward"
                    onClick={() => authoring.reorder("forward")}
                  >
                    {t["com.myoxus.editor.toolbar.bring-forward"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<ArrowDownBigIcon />}
                    data-testid="presentation-arrange-backward"
                    onClick={() => authoring.reorder("backward")}
                  >
                    {t["com.myoxus.editor.toolbar.send-backward"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<ArrowDownBigBottomIcon />}
                    data-testid="presentation-arrange-back"
                    onClick={() => authoring.reorder("back")}
                  >
                    {t["com.myoxus.editor.toolbar.send-to-back"]()}
                  </MenuItem>
                </>
              }
            >
              <Button
                variant="plain"
                size="default"
                prefix={<LayersIcon />}
                suffix={<ChevronDownIcon />}
                disabled={arrangeDisabled}
                aria-label={t["com.myoxus.presentation.toolbar.layer-order"]()}
                tooltip={t["com.myoxus.presentation.toolbar.layer-order"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid="presentation-ribbon-order"
                onMouseDown={keepEditorFocus}
              />
            </Menu>

            <Menu
              contentOptions={{ align: "start" }}
              items={
                <>
                  <MenuItem
                    prefixIcon={<AlignLeftIcon />}
                    disabled={!state.canAlign}
                    data-testid="presentation-align-left"
                    onClick={() => authoring.align("left")}
                  >
                    {t["com.myoxus.editor.toolbar.align-left"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<AlignHorizontalCenterIcon />}
                    disabled={!state.canAlign}
                    data-testid="presentation-align-center-x"
                    onClick={() => authoring.align("center-x")}
                  >
                    {t["com.myoxus.editor.align.horizontal"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<AlignRightIcon />}
                    disabled={!state.canAlign}
                    data-testid="presentation-align-right"
                    onClick={() => authoring.align("right")}
                  >
                    {t["com.myoxus.editor.toolbar.align-right"]()}
                  </MenuItem>
                  <MenuSeparator />
                  <MenuItem
                    prefixIcon={<AlignTopIcon />}
                    disabled={!state.canAlign}
                    data-testid="presentation-align-top"
                    onClick={() => authoring.align("top")}
                  >
                    {t["com.myoxus.editor.align.top"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<AlignVerticalCenterIcon />}
                    disabled={!state.canAlign}
                    data-testid="presentation-align-center-y"
                    onClick={() => authoring.align("center-y")}
                  >
                    {t["com.myoxus.editor.align.vertical"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<AlignBottomIcon />}
                    disabled={!state.canAlign}
                    data-testid="presentation-align-bottom"
                    onClick={() => authoring.align("bottom")}
                  >
                    {t["com.myoxus.editor.align.bottom"]()}
                  </MenuItem>
                  {state.canDistribute && (
                    <>
                      <MenuSeparator />
                      <MenuItem
                        prefixIcon={<DistributeHorizontalIcon />}
                        data-testid="presentation-distribute-x"
                        onClick={() => authoring.distribute("x")}
                      >
                        {t["com.myoxus.editor.align.distribute-horizontal"]()}
                      </MenuItem>
                      <MenuItem
                        prefixIcon={<DistributeVerticalIcon />}
                        data-testid="presentation-distribute-y"
                        onClick={() => authoring.distribute("y")}
                      >
                        {t["com.myoxus.editor.align.distribute-vertical"]()}
                      </MenuItem>
                    </>
                  )}
                </>
              }
            >
              <Button
                variant="plain"
                size="default"
                prefix={<AlignHorizontalCenterIcon />}
                suffix={<ChevronDownIcon />}
                disabled={effectiveReadonly || !state.canAlign}
                aria-label={t["com.myoxus.editor.toolbar.align-objects"]()}
                tooltip={t["com.myoxus.editor.toolbar.align-objects"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid="presentation-ribbon-align-objects"
                onMouseDown={keepEditorFocus}
              />
            </Menu>

            <IconButton
              variant="plain"
              size="default"
              disabled={!state.canRotate}
              aria-label={t["com.myoxus.presentation.toolbar.rotate-right"]()}
              tooltip={t["com.myoxus.presentation.toolbar.rotate-right"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-rotate"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.rotateSelection(90);
              }}
            >
              <RotateIcon />
            </IconButton>

            <IconButton
              variant="plain"
              size="default"
              disabled={!state.canGroup}
              aria-label={t["com.myoxus.keyboardShortcuts.group"]()}
              tooltip={t["com.myoxus.keyboardShortcuts.group"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-group"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.group();
              }}
            >
              <GroupIcon />
            </IconButton>

            <IconButton
              variant="plain"
              size="default"
              disabled={!state.canUngroup}
              aria-label={t["com.myoxus.keyboardShortcuts.unGroup"]()}
              tooltip={t["com.myoxus.keyboardShortcuts.unGroup"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-ungroup"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.ungroup();
              }}
            >
              <UngroupIcon />
            </IconButton>

            <IconButton
              variant={state.isLocked ? "secondary" : "plain"}
              size="default"
              disabled={!state.canLock}
              aria-label={
                state.isLocked
                  ? t["com.myoxus.editor.context-menu.unlock"]()
                  : t["com.myoxus.editor.toolbar.lock"]()
              }
              aria-pressed={state.isLocked}
              tooltip={
                state.isLocked
                  ? t["com.myoxus.editor.context-menu.unlock"]()
                  : t["com.myoxus.editor.toolbar.lock"]()
              }
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-lock"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.toggleLock();
              }}
            >
              {state.isLocked ? <UnlockIcon /> : <LockIcon />}
            </IconButton>

            <IconButton
              variant="plain"
              size="default"
              disabled={!state.canDuplicate}
              aria-label={t["com.myoxus.editor.keyboard.duplicate"]()}
              tooltip={t["com.myoxus.editor.keyboard.duplicate"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-duplicate"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.duplicateSelection();
              }}
            >
              <DuplicateIcon />
            </IconButton>

            <IconButton
              variant="plain"
              size="default"
              disabled={!state.canDelete}
              aria-label={t["Delete"]()}
              tooltip={t["Delete"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="presentation-ribbon-delete"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                authoring.deleteSelection();
              }}
            >
              <DeleteIcon />
            </IconButton>
          </ToolbarScrollGroup>
        </ToolbarRibbonRow>
      )}
    </ToolbarRibbon>
  );
}
