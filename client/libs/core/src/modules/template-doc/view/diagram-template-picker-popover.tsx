// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  BarChart3Icon,
  DatabaseIcon,
  DiagramIcon,
  GitBranchIcon,
  LayoutTemplateIcon,
  MindmapIcon,
  NetworkIcon,
  TimelineIcon,
  WorkflowIcon,
} from "@myoxus/icons/react";
import {
  Alert,
  Badge,
  Box,
  Button,
  Card,
  ConfirmModal,
  Divider,
  EmptyState,
  EmptyStateTitle,
  Group,
  IconButton,
  Loading,
  MediaPreviewFrame,
  MediaPreviewImage,
  MyoxusSegmentedControl,
  MyoxusText,
  notify,
  Popover,
  PopoverContent,
  PopoverTarget,
  Scrollable,
  SearchInput,
  SimpleGrid,
  Skeleton,
  Stack,
  ThemeIcon,
} from "@myoxus/ui-facade";
import {
  type ComponentType,
  type MouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  type DiagramTemplateCategory,
  type DiagramTemplateComplexity,
  type DiagramTemplateFormat,
  normalizeDiagramTemplateType,
  type WorkspaceDiagramTemplateBundleDescriptor,
  type WorkspaceDiagramTemplateEntryDescriptor,
} from "../services/template-doc";
import { useDiagramTemplates } from "./use-diagram-templates";

export interface DiagramTemplateSelection {
  entry: WorkspaceDiagramTemplateEntryDescriptor;
  source: string;
}

export interface DiagramTemplatePickerPopoverProps {
  /** Restrict templates to a specific format (`mermaid` or `bpmn`). */
  format?: DiagramTemplateFormat;
  /** Restrict templates to a specific diagram family (aliases normalized automatically). */
  diagramType?: string;
  /** Enable category filter chips and diagram-family tags when browsing across families. */
  multiFamily?: boolean;
  /** Compact toolbar icon button or labeled button trigger. Defaults to `"icon"`. */
  triggerVariant?: "icon" | "button";
  /** Custom label for the button text or icon tooltip/aria-label. */
  triggerLabel?: string;
  /** Size forwarded to the compact `"icon"` trigger. Defaults to `"default"`. */
  triggerSize?: "small" | "default" | "large";
  /** Variant forwarded to the labeled `"button"` trigger. Defaults to `"secondary"`. */
  buttonVariant?: "primary" | "secondary" | "plain";
  /** Prevent pointerdown focus steal so canvas/edgeless studios keep active selection. */
  preserveFocus?: boolean;
  /** Hide the trigger completely once templates finish loading with zero available entries. */
  hideWhenEmpty?: boolean;
  /** Called whenever trigger visibility changes (for example when `hideWhenEmpty` hides or reveals the trigger). */
  onTriggerVisibleChange?: (visible: boolean) => void;
  /** When `true`, prompt via `ConfirmModal` (`autoFocusConfirm={false}`) before applying. */
  hasExistingContent?: boolean;
  /** Invoked after template source is fetched (and confirmed when `hasExistingContent` is true). */
  onSelectTemplate: (
    selection: DiagramTemplateSelection,
  ) => void | Promise<void>;
  /** Controlled open state. */
  open?: boolean;
  /** Called whenever open state changes. */
  onOpenChange?: (open: boolean) => void;
  /** Popover placement relative to its trigger. Defaults to `"bottom-start"`. */
  position?:
    | "top"
    | "top-start"
    | "top-end"
    | "bottom"
    | "bottom-start"
    | "bottom-end"
    | "left"
    | "right";
  /** Disable the trigger button. */
  disabled?: boolean;
  /** Pre-loaded template bundles for tests, stories, or parent-owned queries. */
  providedTemplates?: readonly WorkspaceDiagramTemplateBundleDescriptor[];
  /** Optional source loader override paired with `providedTemplates` or tests. */
  loadSource?: (
    entry: WorkspaceDiagramTemplateEntryDescriptor,
    signal?: AbortSignal,
  ) => Promise<string>;
  /** Optional test ID applied to the trigger button. */
  testId?: string;
}

type ComplexityFilter = "all" | DiagramTemplateComplexity;
type CategoryFilter = "all" | DiagramTemplateCategory;

interface BundleTemplateGroup {
  bundleTemplateId: string;
  bundleSlug: string;
  bundleTitle: string;
  entries: WorkspaceDiagramTemplateEntryDescriptor[];
}

const CATEGORY_OPTIONS: readonly CategoryFilter[] = [
  "all",
  "processes",
  "software",
  "planning",
  "data",
];

const SKELETON_CARD_KEYS = [
  "skeleton-1",
  "skeleton-2",
  "skeleton-3",
  "skeleton-4",
];

const DIAGRAM_TYPE_LABEL_KEYS = {
  architecture: "com.myoxus.editor.mermaid.diagram-type-architecture",
  block: "com.myoxus.editor.mermaid.diagram-type-block",
  c4: "com.myoxus.editor.mermaid.diagram-type-c4",
  classDiagram: "com.myoxus.editor.mermaid.diagram-type-class",
  erDiagram: "com.myoxus.editor.mermaid.diagram-type-er",
  flowchart: "com.myoxus.editor.mermaid.diagram-type-flowchart",
  gantt: "com.myoxus.editor.mermaid.diagram-type-gantt",
  gitGraph: "com.myoxus.editor.mermaid.diagram-type-git-graph",
  journey: "com.myoxus.editor.mermaid.diagram-type-journey",
  kanban: "com.myoxus.editor.mermaid.diagram-type-kanban",
  mindmap: "com.myoxus.editor.mermaid.diagram-type-mindmap",
  packet: "com.myoxus.editor.mermaid.diagram-type-packet",
  pie: "com.myoxus.editor.mermaid.diagram-type-pie",
  quadrantChart: "com.myoxus.editor.mermaid.diagram-type-quadrant",
  radar: "com.myoxus.editor.mermaid.diagram-type-radar",
  requirementDiagram: "com.myoxus.editor.mermaid.diagram-type-requirement",
  sankey: "com.myoxus.editor.mermaid.diagram-type-sankey",
  sequenceDiagram: "com.myoxus.editor.mermaid.diagram-type-sequence",
  "stateDiagram-v2": "com.myoxus.editor.mermaid.diagram-type-state",
  timeline: "com.myoxus.editor.mermaid.diagram-type-timeline",
  treemap: "com.myoxus.editor.mermaid.diagram-type-treemap",
  xychart: "com.myoxus.editor.mermaid.diagram-type-xychart",
} as const;

function resolveDiagramTypeLabel(
  t: ReturnType<typeof useI18n>,
  entry: Pick<
    WorkspaceDiagramTemplateEntryDescriptor,
    "diagramType" | "format"
  >,
): string {
  const normalized = normalizeDiagramTemplateType(entry.diagramType);
  if (entry.format === "bpmn" || normalized.toLowerCase() === "bpmn") {
    return "BPMN";
  }
  const key =
    DIAGRAM_TYPE_LABEL_KEYS[normalized as keyof typeof DIAGRAM_TYPE_LABEL_KEYS];
  if (key) {
    return t[key]();
  }
  return normalized || entry.format.toUpperCase();
}

function resolveFallbackIcon(
  entry: Pick<
    WorkspaceDiagramTemplateEntryDescriptor,
    "diagramType" | "format"
  >,
): ComponentType {
  const normalized = normalizeDiagramTemplateType(entry.diagramType);
  if (entry.format === "bpmn" || normalized.toLowerCase() === "bpmn") {
    return WorkflowIcon;
  }
  switch (normalized) {
    case "mindmap":
      return MindmapIcon;
    case "timeline":
    case "gantt":
      return TimelineIcon;
    case "gitGraph":
      return GitBranchIcon;
    case "erDiagram":
      return DatabaseIcon;
    case "architecture":
    case "c4":
    case "block":
    case "packet":
      return NetworkIcon;
    case "pie":
    case "quadrantChart":
    case "radar":
    case "sankey":
    case "xychart":
    case "treemap":
      return BarChart3Icon;
    default:
      return DiagramIcon;
  }
}

function entryKey(
  entry: Pick<
    WorkspaceDiagramTemplateEntryDescriptor,
    "bundleRevisionId" | "id"
  >,
): string {
  return `${entry.bundleRevisionId}:${entry.id}`;
}

function matchesSearch(
  entry: WorkspaceDiagramTemplateEntryDescriptor,
  familyLabel: string,
  tokens: readonly string[],
): boolean {
  if (tokens.length === 0) return true;
  const haystack = [
    entry.title,
    entry.description,
    entry.diagramType,
    familyLabel,
    entry.format,
    entry.category,
    entry.bundleTitle,
    ...entry.tags,
  ]
    .join(" ")
    .toLowerCase();
  return tokens.every((token) => haystack.includes(token));
}

function preventFocusSteal(event: MouseEvent<HTMLElement>): void {
  event.preventDefault();
}

/**
 * Shared visual diagram template picker popover composed strictly from
 * `@myoxus/ui-facade` primitives. Supports compact toolbar icon triggers and
 * labeled buttons, live search, complexity/category filters, multi-bundle
 * section grouping, SVG preview thumbnails with family-icon fallback, and
 * non-destructive `ConfirmModal` overwrite protection.
 */
export function DiagramTemplatePickerPopover({
  format,
  diagramType,
  multiFamily = false,
  triggerVariant = "icon",
  triggerLabel,
  triggerSize = "default",
  buttonVariant = "secondary",
  preserveFocus = false,
  hideWhenEmpty = false,
  onTriggerVisibleChange,
  hasExistingContent = false,
  onSelectTemplate,
  open: controlledOpen,
  onOpenChange,
  position = "bottom-start",
  disabled = false,
  providedTemplates,
  loadSource: loadSourceOverride,
  testId = "diagram-template-picker-trigger",
}: DiagramTemplatePickerPopoverProps) {
  const t = useI18n();
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  const isControlled = controlledOpen !== undefined;
  const isOpen = isControlled ? controlledOpen : uncontrolledOpen;

  const setOpened = useCallback(
    (next: boolean) => {
      if (!isControlled) {
        setUncontrolledOpen(next);
      }
      onOpenChange?.(next);
    },
    [isControlled, onOpenChange],
  );

  const {
    status,
    entries,
    refresh,
    refreshSilent,
    failedPreviewUrls,
    markPreviewFailed,
    loadSource,
  } = useDiagramTemplates({
    format,
    diagramType,
    providedTemplates,
    loadSource: loadSourceOverride,
    enabled: isOpen || hideWhenEmpty,
  });

  const [query, setQuery] = useState("");
  const [complexity, setComplexity] = useState<ComplexityFilter>("all");
  const [category, setCategory] = useState<CategoryFilter>("all");
  const [applyingKey, setApplyingKey] = useState<string | null>(null);
  const [applyError, setApplyError] = useState<string | null>(null);
  const [pendingConfirmEntry, setPendingConfirmEntry] =
    useState<WorkspaceDiagramTemplateEntryDescriptor | null>(null);

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const applyAbortRef = useRef<AbortController | null>(null);
  const applyingRef = useRef(false);
  const applyOriginRef = useRef<"direct" | "confirm" | null>(null);
  const wasOpenRef = useRef(isOpen);
  const prevScopeRef = useRef<{
    format: DiagramTemplateFormat | undefined;
    diagramType: string | undefined;
  }>({ format, diagramType });
  const mountedRef = useRef(true);

  const cancelInFlightApply = useCallback(() => {
    applyAbortRef.current?.abort();
    applyAbortRef.current = null;
    applyOriginRef.current = null;
    applyingRef.current = false;
    setApplyingKey(null);
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      applyAbortRef.current?.abort();
      applyAbortRef.current = null;
      applyOriginRef.current = null;
      applyingRef.current = false;
    };
  }, []);

  useEffect(() => {
    const wasOpen = wasOpenRef.current;
    wasOpenRef.current = isOpen;

    if (!isOpen) {
      if (applyOriginRef.current === "direct") {
        cancelInFlightApply();
      }
      setQuery("");
      setComplexity("all");
      setCategory("all");
      setApplyError(null);
      return;
    }
    setApplyError(null);
    if (!wasOpen && !providedTemplates) {
      refreshSilent();
    }
    const frameId = requestAnimationFrame(() => {
      searchInputRef.current?.focus();
    });
    return () => {
      cancelAnimationFrame(frameId);
    };
  }, [cancelInFlightApply, isOpen, providedTemplates, refreshSilent]);

  useEffect(() => {
    if (
      prevScopeRef.current.format === format &&
      prevScopeRef.current.diagramType === diagramType
    ) {
      return;
    }
    prevScopeRef.current = { format, diagramType };
    cancelInFlightApply();
    setQuery("");
    setComplexity("all");
    setCategory("all");
    setApplyError(null);
    setPendingConfirmEntry(null);
  }, [cancelInFlightApply, diagramType, format]);

  useEffect(() => {
    if (hideWhenEmpty && isOpen && status === "ready" && entries.length === 0) {
      setOpened(false);
    }
  }, [entries.length, hideWhenEmpty, isOpen, setOpened, status]);

  const queryTokens = useMemo(
    () =>
      query
        .trim()
        .toLowerCase()
        .split(/\s+/)
        .filter((token) => token.length > 0),
    [query],
  );

  const filteredEntries = useMemo(() => {
    return entries.filter((entry) => {
      if (complexity !== "all" && entry.complexity !== complexity) {
        return false;
      }
      if (
        multiFamily &&
        category !== "all" &&
        entry.category.toLowerCase() !== category
      ) {
        return false;
      }
      const familyLabel = resolveDiagramTypeLabel(t, entry);
      return matchesSearch(entry, familyLabel, queryTokens);
    });
  }, [category, complexity, entries, multiFamily, queryTokens, t]);

  const groupedBundles = useMemo<readonly BundleTemplateGroup[]>(() => {
    const groupsByBundleId = new Map<string, BundleTemplateGroup>();
    const ordered: BundleTemplateGroup[] = [];
    for (const entry of filteredEntries) {
      let group = groupsByBundleId.get(entry.bundleTemplateId);
      if (!group) {
        group = {
          bundleTemplateId: entry.bundleTemplateId,
          bundleSlug: entry.bundleSlug,
          bundleTitle: entry.bundleTitle,
          entries: [],
        };
        groupsByBundleId.set(entry.bundleTemplateId, group);
        ordered.push(group);
      }
      group.entries.push(entry);
    }
    return ordered;
  }, [filteredEntries]);

  const showBundleHeaders = groupedBundles.length > 1;
  const hasActiveFilters =
    query.trim().length > 0 ||
    complexity !== "all" ||
    (multiFamily && category !== "all");

  const clearFilters = useCallback(() => {
    setQuery("");
    setComplexity("all");
    setCategory("all");
    searchInputRef.current?.focus();
  }, []);

  const applyTemplateEntry = useCallback(
    async (
      entry: WorkspaceDiagramTemplateEntryDescriptor,
      origin: "direct" | "confirm",
    ) => {
      if (applyingRef.current) return;
      applyingRef.current = true;
      applyOriginRef.current = origin;
      const key = entryKey(entry);
      applyAbortRef.current?.abort();
      const controller = new AbortController();
      applyAbortRef.current = controller;
      setApplyingKey(key);
      setApplyError(null);
      try {
        const source = await loadSource(entry, controller.signal);
        if (controller.signal.aborted || !mountedRef.current) return;
        await onSelectTemplate({ entry, source });
        if (controller.signal.aborted || !mountedRef.current) return;
        if (origin === "direct") {
          setOpened(false);
        } else {
          setPendingConfirmEntry(null);
        }
      } catch {
        if (controller.signal.aborted || !mountedRef.current) return;
        const message = t["com.myoxus.editor.diagram.template.apply-error"]();
        if (origin === "direct") {
          setApplyError(message);
        } else {
          setPendingConfirmEntry(null);
          notify.error({
            title: t["com.myoxus.editor.toolbar.diagram-templates"](),
            message,
          });
        }
      } finally {
        if (applyAbortRef.current === controller) {
          applyAbortRef.current = null;
          applyOriginRef.current = null;
          applyingRef.current = false;
          if (mountedRef.current) {
            setApplyingKey(null);
          }
        }
      }
    },
    [loadSource, onSelectTemplate, setOpened, t],
  );

  const handleCardClick = useCallback(
    (entry: WorkspaceDiagramTemplateEntryDescriptor) => {
      if (applyingRef.current) return;
      if (hasExistingContent) {
        setOpened(false);
        setPendingConfirmEntry(entry);
        return;
      }
      void applyTemplateEntry(entry, "direct");
    },
    [applyTemplateEntry, hasExistingContent, setOpened],
  );

  const handleConfirmReplace = useCallback(async () => {
    if (!pendingConfirmEntry) return;
    await applyTemplateEntry(pendingConfirmEntry, "confirm");
  }, [applyTemplateEntry, pendingConfirmEntry]);

  const isTriggerHidden =
    hideWhenEmpty &&
    entries.length === 0 &&
    !isOpen &&
    (status === "idle" || status === "loading" || status === "ready");

  useEffect(() => {
    onTriggerVisibleChange?.(!isTriggerHidden);
  }, [isTriggerHidden, onTriggerVisibleChange]);

  if (isTriggerHidden) {
    return null;
  }

  const popoverTitle = t["com.myoxus.editor.toolbar.diagram-templates"]();
  const iconTriggerLabel = triggerLabel ?? popoverTitle;
  const buttonTriggerLabel =
    triggerLabel ?? t["com.myoxus.editor.diagram.template.browse"]();
  const isAnyApplying = applyingKey !== null;

  const complexityOptions = [
    {
      value: "all",
      label: t["com.myoxus.diagrams.catalog.category.all"](),
      testId: "diagram-template-complexity-all",
    },
    {
      value: "starter",
      label: t["com.myoxus.editor.diagram.template.complexity.starter"](),
      testId: "diagram-template-complexity-starter",
    },
    {
      value: "advanced",
      label: t["com.myoxus.editor.diagram.template.complexity.advanced"](),
      testId: "diagram-template-complexity-advanced",
    },
  ] as const;

  const categoryLabelFor = (value: CategoryFilter): string => {
    switch (value) {
      case "processes":
        return t["com.myoxus.diagrams.catalog.category.processes"]();
      case "software":
        return t["com.myoxus.diagrams.catalog.category.software"]();
      case "planning":
        return t["com.myoxus.diagrams.catalog.category.planning"]();
      case "data":
        return t["com.myoxus.diagrams.catalog.category.data"]();
      default:
        return t["com.myoxus.diagrams.catalog.category.all"]();
    }
  };

  const renderCard = (entry: WorkspaceDiagramTemplateEntryDescriptor) => {
    const key = entryKey(entry);
    const isCardApplying = applyingKey === key;
    const hasLivePreview =
      Boolean(entry.previewUrl) && !failedPreviewUrls.has(entry.previewUrl!);
    const familyLabel = resolveDiagramTypeLabel(t, entry);
    const FallbackIcon = resolveFallbackIcon(entry);

    return (
      <Card
        key={key}
        component="button"
        type="button"
        interactive
        withBorder
        fullHeight
        padding="sm"
        disabled={isAnyApplying}
        aria-busy={isCardApplying}
        data-testid={`diagram-template-card-${entry.id}`}
        style={{ width: "100%" }}
        onMouseDown={preserveFocus ? preventFocusSteal : undefined}
        onClick={() => handleCardClick(entry)}
      >
        <Stack gap="xs" h="100%" justify="space-between" w="100%">
          <Stack gap="xs" w="100%">
            <MediaPreviewFrame aspectRatio="16 / 9" fit="contain">
              {hasLivePreview && entry.previewUrl ? (
                <MediaPreviewImage
                  src={entry.previewUrl}
                  alt=""
                  fit="contain"
                  onError={() => markPreviewFailed(entry.previewUrl!)}
                />
              ) : (
                <Stack
                  align="center"
                  gap="2xs"
                  data-testid={`diagram-template-fallback-${entry.id}`}
                >
                  <ThemeIcon variant="light" size="md">
                    <FallbackIcon />
                  </ThemeIcon>
                  <MyoxusText
                    tone="secondary"
                    typographySlot="caption"
                    truncate
                  >
                    {familyLabel}
                  </MyoxusText>
                </Stack>
              )}
            </MediaPreviewFrame>
            <Stack gap="2xs" w="100%">
              <MyoxusText
                typographySlot="label-strong"
                lineClamp={2}
                title={entry.title}
              >
                {entry.title}
              </MyoxusText>
              {entry.description ? (
                <MyoxusText
                  tone="secondary"
                  typographySlot="caption"
                  lineClamp={2}
                >
                  {entry.description}
                </MyoxusText>
              ) : null}
            </Stack>
          </Stack>
          <Group
            justify="space-between"
            align="center"
            gap="xs"
            wrap="nowrap"
            w="100%"
          >
            <Group gap="2xs" wrap="wrap" miw={0}>
              <Badge
                tone={entry.complexity === "advanced" ? "info" : "neutral"}
              >
                {entry.complexity === "advanced"
                  ? t[
                      "com.myoxus.editor.diagram.template.complexity.advanced"
                    ]()
                  : t[
                      "com.myoxus.editor.diagram.template.complexity.starter"
                    ]()}
              </Badge>
              {multiFamily ? (
                <Badge tone="neutral" truncate>
                  {familyLabel}
                </Badge>
              ) : null}
            </Group>
            {isCardApplying ? (
              <Box
                flex="0 0 auto"
                data-testid={`diagram-template-applying-${entry.id}`}
              >
                <Loading size="var(--mantine-spacing-md)" />
              </Box>
            ) : null}
          </Group>
        </Stack>
      </Card>
    );
  };

  return (
    <>
      <Popover
        open={isOpen}
        onOpenChange={setOpened}
        width="min(32.5rem, calc(100vw - 2rem))"
        position={position}
        fitViewport
        trapFocus
        returnFocus={!preserveFocus}
        closeOnEscape
        closeOnClickOutside
      >
        <PopoverTarget>
          {triggerVariant === "button" ? (
            <Button
              variant={buttonVariant}
              prefix={<LayoutTemplateIcon />}
              disabled={disabled}
              data-testid={testId}
              aria-haspopup="dialog"
              aria-expanded={isOpen}
              onMouseDown={preserveFocus ? preventFocusSteal : undefined}
              onClick={() => setOpened(!isOpen)}
            >
              {buttonTriggerLabel}
            </Button>
          ) : (
            <IconButton
              size={triggerSize}
              disabled={disabled}
              data-testid={testId}
              aria-label={iconTriggerLabel}
              aria-haspopup="dialog"
              aria-expanded={isOpen}
              tooltip={iconTriggerLabel}
              tooltipOptions={{ opened: isOpen ? false : undefined }}
              onMouseDown={preserveFocus ? preventFocusSteal : undefined}
              onClick={() => setOpened(!isOpen)}
            >
              <LayoutTemplateIcon />
            </IconButton>
          )}
        </PopoverTarget>
        <PopoverContent
          role="dialog"
          aria-label={popoverTitle}
          data-testid="diagram-template-picker-popover"
          onKeyDown={(event) => {
            if (event.key !== "Escape") {
              event.stopPropagation();
            }
          }}
        >
          <Stack gap="sm">
            <Group
              justify="space-between"
              align="center"
              gap="xs"
              wrap="nowrap"
            >
              <MyoxusText typographySlot="card-title">
                {popoverTitle}
              </MyoxusText>
              {status === "ready" && entries.length > 0 ? (
                <MyoxusText tone="secondary" typographySlot="caption">
                  {filteredEntries.length}
                </MyoxusText>
              ) : null}
            </Group>

            <SearchInput
              ref={searchInputRef}
              data-autofocus
              data-testid="diagram-template-search"
              block
              value={query}
              onChange={setQuery}
              placeholder={t["com.myoxus.editor.diagram.template.search"]()}
              aria-label={t["com.myoxus.editor.diagram.template.search"]()}
            />

            <Stack gap="xs">
              <MyoxusSegmentedControl
                layout="fluid"
                testId="diagram-template-complexity-filter"
                aria-label={t[
                  "com.myoxus.editor.diagram.template.complexity.label"
                ]()}
                value={complexity}
                data={complexityOptions}
                onChange={(next) => setComplexity(next as ComplexityFilter)}
              />
              {multiFamily ? (
                <Group
                  gap="xs"
                  wrap="wrap"
                  role="group"
                  aria-label={popoverTitle}
                  data-testid="diagram-template-category-filter"
                >
                  {CATEGORY_OPTIONS.map((item) => (
                    <Button
                      key={item}
                      type="button"
                      variant={category === item ? "primary" : "secondary"}
                      aria-pressed={category === item}
                      data-testid={`diagram-template-category-${item}`}
                      onMouseDown={
                        preserveFocus ? preventFocusSteal : undefined
                      }
                      onClick={() => setCategory(item)}
                    >
                      {categoryLabelFor(item)}
                    </Button>
                  ))}
                </Group>
              ) : null}
            </Stack>

            {applyError ? (
              <Alert
                role="alert"
                title={applyError}
                data-testid="diagram-template-apply-error"
              />
            ) : null}

            <Divider />

            <Scrollable.Viewport
              autosize
              maxHeight="26.25rem"
              scrollbars="y"
              offsetScrollbars="y"
            >
              {status === "idle" || status === "loading" ? (
                <SimpleGrid
                  cols={2}
                  spacing="sm"
                  data-testid="diagram-template-loading"
                >
                  {SKELETON_CARD_KEYS.map((skeletonKey) => (
                    <Card key={skeletonKey} withBorder padding="sm">
                      <Stack gap="xs">
                        <Skeleton variant="rounded" height="5.5rem" />
                        <Skeleton height="0.875rem" width="72%" />
                        <Skeleton height="0.75rem" width="100%" />
                        <Skeleton height="1.125rem" width="4rem" />
                      </Stack>
                    </Card>
                  ))}
                </SimpleGrid>
              ) : status === "error" ? (
                <Alert
                  role="alert"
                  title={t["com.myoxus.editor.diagram.template.load-error"]()}
                  data-testid="diagram-template-error"
                >
                  <Button
                    variant="secondary"
                    data-testid="diagram-template-retry"
                    onClick={refresh}
                  >
                    {t["Retry"]()}
                  </Button>
                </Alert>
              ) : filteredEntries.length === 0 ? (
                <EmptyState
                  data-testid="diagram-template-empty"
                  title={
                    <EmptyStateTitle icon={<LayoutTemplateIcon />}>
                      {t["com.myoxus.editor.diagram.template.empty"]()}
                    </EmptyStateTitle>
                  }
                  description={t[
                    "com.myoxus.editor.diagram.template.empty-description"
                  ]()}
                  cta={
                    hasActiveFilters ? (
                      <Button
                        variant="secondary"
                        data-testid="diagram-template-clear-filters"
                        onClick={clearFilters}
                      >
                        {t["com.myoxus.templates.library.clear-filters"]()}
                      </Button>
                    ) : null
                  }
                />
              ) : showBundleHeaders ? (
                <Stack gap="md">
                  {groupedBundles.map((group) => (
                    <Stack key={group.bundleTemplateId} gap="xs">
                      <MyoxusText
                        typographySlot="label-compact"
                        tone="secondary"
                        data-testid={`diagram-template-bundle-header-${group.bundleSlug}`}
                      >
                        {group.bundleTitle}
                      </MyoxusText>
                      <SimpleGrid cols={2} spacing="sm">
                        {group.entries.map(renderCard)}
                      </SimpleGrid>
                    </Stack>
                  ))}
                </Stack>
              ) : (
                <SimpleGrid cols={2} spacing="sm">
                  {filteredEntries.map(renderCard)}
                </SimpleGrid>
              )}
            </Scrollable.Viewport>
          </Stack>
        </PopoverContent>
      </Popover>

      <ConfirmModal
        open={pendingConfirmEntry !== null}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) {
            setPendingConfirmEntry(null);
          }
        }}
        autoFocusConfirm={false}
        title={t["com.myoxus.editor.diagram.template.replace-title"]()}
        description={
          pendingConfirmEntry
            ? t["com.myoxus.editor.diagram.template.replace-confirm"]({
                name: pendingConfirmEntry.title,
              })
            : undefined
        }
        confirmText={t["com.myoxus.editor.mermaid.visual-replace"]()}
        cancelText={t["com.myoxus.confirmModal.button.cancel"]()}
        onCancel={() => setPendingConfirmEntry(null)}
        onConfirm={handleConfirmReplace}
      />
    </>
  );
}
