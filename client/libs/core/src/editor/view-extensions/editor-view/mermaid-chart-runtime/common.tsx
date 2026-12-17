// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { ArrowDownSmallIcon, ArrowUpSmallIcon, TrashIcon } from "@myoxus/icons";
import { Group, IconButton } from "@myoxus/ui-facade";
import {
  localizedChartNumber,
  localizedChartPreciseNumber,
} from "@myoxus/ui-facade/charts";
import type { MermaidPageViewportProjection } from "@virgultum/block-mermaid";
import {
  type ReactNode,
  type SyntheticEvent,
  useCallback,
  useEffect,
  useRef,
} from "react";

import {
  MermaidEditorWorkbench,
  useMermaidSelectionAction,
} from "../mermaid-editor-workbench";
import { MermaidEmbeddedActions } from "../mermaid-embedded-actions";

// Order hues so adjacent series stay visually distinct in both Light and Dark
// themes (where primary and processing share similar blue lightness).
export const CHART_COLORS = [
  "var(--myoxus-primary-color)",
  "var(--myoxus-warning-color)",
  "var(--myoxus-success-color)",
  "var(--myoxus-error-color)",
  "var(--myoxus-processing-color)",
] as const;

export const CHART_POPOVER_Z_INDEX = "var(--myoxus-z-index-popover)";

export const CHART_POPOVER_SCROLL_MAX_HEIGHT =
  "calc(var(--myoxus-popover-available-height, 60dvh) - 6.5rem)";

export const CHART_TABBED_POPOVER_SCROLL_MAX_HEIGHT =
  "calc(var(--myoxus-popover-available-height, 60dvh) - 9.5rem)";

export function useChartNumberFormatters() {
  const t = useI18n();
  const locale = t.language || undefined;
  const formatNumber = useCallback(
    (value: number) => localizedChartNumber(value, locale),
    [locale],
  );
  const formatPreciseNumber = useCallback(
    (value: number) => localizedChartPreciseNumber(value, locale),
    [locale],
  );
  return { formatNumber, formatPreciseNumber, locale };
}

export function stopEditorEvent(event: SyntheticEvent) {
  event.stopPropagation();
}

export function Actions({
  deleteLabel,
  disabled,
  downDisabled = false,
  downLabel,
  onDelete,
  onDown,
  onUp,
  upDisabled = false,
  upLabel,
}: {
  readonly deleteLabel?: string;
  readonly disabled: boolean;
  readonly downDisabled?: boolean;
  readonly downLabel: string;
  readonly onDelete?: () => void;
  readonly onDown: () => void;
  readonly onUp: () => void;
  readonly upDisabled?: boolean;
  readonly upLabel: string;
}) {
  return (
    <Group gap="xs" wrap="nowrap">
      <IconButton
        aria-label={upLabel}
        disabled={disabled || upDisabled}
        icon={<ArrowUpSmallIcon />}
        onClick={onUp}
        tooltip={upLabel}
        variant="plain"
      />
      <IconButton
        aria-label={downLabel}
        disabled={disabled || downDisabled}
        icon={<ArrowDownSmallIcon />}
        onClick={onDown}
        tooltip={downLabel}
        variant="plain"
      />
      {onDelete && deleteLabel ? (
        <IconButton
          aria-label={deleteLabel}
          disabled={disabled}
          icon={<TrashIcon />}
          onClick={onDelete}
          tooltip={deleteLabel}
          variant="plain"
        />
      ) : null}
    </Group>
  );
}

export function ChartEditorSurface({
  actionTarget,
  children,
  context,
  contextTitle,
  embedded = false,
  contextOpened,
  onCloseContext,
  pageViewport,
  selectedId,
  selectionAction,
  toolbar,
  workareaLabel,
}: {
  readonly actionTarget?: HTMLElement | null;
  readonly children: ReactNode;
  readonly context: ReactNode;
  readonly contextTitle: ReactNode;
  readonly embedded?: boolean;
  readonly contextOpened?: boolean;
  readonly onCloseContext: () => void;
  readonly pageViewport?: MermaidPageViewportProjection;
  readonly selectedId?: string;
  readonly selectionAction: {
    readonly disabled: boolean;
    readonly label: string;
    readonly onSelect: () => void;
    readonly register: Parameters<
      typeof useMermaidSelectionAction
    >[0]["register"];
    readonly selectionKey?: string;
  };
  readonly toolbar: ReactNode;
  readonly workareaLabel: string;
}) {
  const workareaRef = useRef<HTMLDivElement>(null);
  const returnFocusRef = useRef<HTMLElement | null>(null);
  useMermaidSelectionAction({
    ...selectionAction,
    selectionKey: selectionAction.selectionKey ?? selectedId,
  });

  useEffect(() => {
    if (!selectedId) return;
    returnFocusRef.current =
      Array.from(
        workareaRef.current?.querySelectorAll<HTMLElement>(
          "[data-chart-axis-id], [data-chart-category-id], [data-chart-comment-id], [data-chart-curve-id], [data-chart-item-id], [data-chart-link-id], [data-chart-node-id], [data-chart-point-id], [data-chart-plot-id]",
        ) ?? [],
      ).find(
        (element) =>
          element.dataset.chartItemId === selectedId ||
          element.dataset.chartCommentId === selectedId ||
          element.dataset.chartLinkId === selectedId ||
          element.dataset.chartNodeId === selectedId ||
          element.dataset.chartAxisId === selectedId ||
          element.dataset.chartCurveId === selectedId ||
          element.dataset.chartPointId === selectedId ||
          element.dataset.chartPlotId === selectedId ||
          element.dataset.chartCategoryId === selectedId,
      ) ?? null;
  }, [selectedId]);

  return (
    <MermaidEditorWorkbench
      actionTarget={actionTarget}
      context={context}
      contextCompact={embedded}
      contextOpened={contextOpened ?? Boolean(selectedId)}
      contextTitle={contextTitle}
      isolateEvents={!embedded}
      onContextOpenChange={(opened) => {
        if (!opened) onCloseContext();
      }}
      pageViewport={embedded ? undefined : pageViewport}
      returnFocusRef={returnFocusRef}
      toolbar={embedded ? null : toolbar}
      workareaLabel={workareaLabel}
    >
      {embedded && toolbar ? (
        <MermaidEmbeddedActions
          actions={toolbar}
          label={workareaLabel}
          placement="inline"
        />
      ) : null}
      <div ref={workareaRef}>{children}</div>
    </MermaidEditorWorkbench>
  );
}
