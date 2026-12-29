// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import "./availability-timeline.css";

import { Box, Group, Stack } from "@mantine/core";
import {
  CheckCircleIcon,
  InformationIcon,
  LockIcon,
} from "@myoxus/icons/react";
import { type KeyboardEvent, type MouseEvent, useMemo, useState } from "react";

import { Avatar } from "./avatar";
import { Button } from "./button";
import { Skeleton } from "./feedback";
import { Tooltip } from "./helpers/tooltip";
import { Scrollable } from "./scrollable";
import { MyoxusText } from "./typography";

export type AvailabilityTimelineBlockKind = "known" | "anonymized";

export interface AvailabilityTimelineBlock {
  id: string;
  /** Start offset in minutes from 00:00 of the displayed day (`0..1440`). */
  startMinute: number;
  /** End offset in minutes from 00:00 of the displayed day (`0..1440`). */
  endMinute: number;
  kind: AvailabilityTimelineBlockKind;
  /** Displayed ONLY for `known` blocks; ignored for `anonymized` blocks. */
  title?: string | null;
  tentative?: boolean;
}

export type AvailabilityTimelineCoverage =
  "full" | "partial-private" | "partial-none";

export interface AvailabilityTimelineRow {
  id: string;
  name: string;
  subtitle?: string | null;
  avatarUrl?: string | null;
  coverage: AvailabilityTimelineCoverage;
  coverageLabel: string;
  blocks: readonly AvailabilityTimelineBlock[];
}

export interface AvailabilityTimelineWindow {
  startMinute: number;
  endMinute: number;
}

export interface AvailabilityTimelineLabels {
  gridAriaLabel: string;
  personColumnLabel: string;
  busyLabel: string;
  proposedLabel: string;
  conflictLabel: string;
  fullDayToggleLabel: string;
  workingHoursToggleLabel: string;
  emptyLabel: string;
  formatHour: (hour: number) => string;
  formatRange: (startMinute: number, endMinute: number) => string;
}

export interface AvailabilityTimelineProps {
  dateLabel: string;
  timezoneLabel?: string | null;
  rows: readonly AvailabilityTimelineRow[];
  proposedWindow?: AvailabilityTimelineWindow | null;
  onSelectWindow?: (next: AvailabilityTimelineWindow) => void;
  /** Default visible start minute (default `480` = 08:00). */
  workingStartMinute?: number;
  /** Default visible end minute (default `1080` = 18:00). */
  workingEndMinute?: number;
  /** Snap step in minutes for pointer/keyboard retiming (default `15`). */
  stepMinutes?: number;
  labels: AvailabilityTimelineLabels;
  loading?: boolean;
  truncatedNote?: string | null;
  testId?: string;
}

const MINUTES_PER_DAY = 24 * 60;

function clamp(value: number, min: number, max: number) {
  return Math.min(Math.max(value, min), max);
}

function overlaps(
  aStart: number,
  aEnd: number,
  bStart: number,
  bEnd: number,
): boolean {
  return aStart < bEnd && aEnd > bStart;
}

function CoverageIcon({
  coverage,
}: {
  coverage: AvailabilityTimelineCoverage;
}) {
  if (coverage === "full") {
    return (
      <Box
        component="span"
        c="var(--myoxus-success-color, var(--mantine-color-green-filled))"
        display="inline-flex"
        aria-hidden="true"
      >
        <CheckCircleIcon />
      </Box>
    );
  }
  if (coverage === "partial-private") {
    return (
      <Box
        component="span"
        c="var(--mantine-color-dimmed)"
        display="inline-flex"
        aria-hidden="true"
      >
        <LockIcon />
      </Box>
    );
  }
  return (
    <Box
      component="span"
      c="var(--mantine-color-dimmed)"
      display="inline-flex"
      aria-hidden="true"
    >
      <InformationIcon />
    </Box>
  );
}

/**
 * Product-neutral desktop horizontal availability grid.
 *
 * Renders solid theme-tinted blocks for known workspace events, WCAG-2.1-AA
 * diagonally hatched blocks for anonymized busy windows (never revealing
 * titles), honest per-row coverage indicators, and an interactive proposed
 * meeting window overlay with pointer click and keyboard arrow retiming.
 */
export function AvailabilityTimeline({
  dateLabel,
  timezoneLabel,
  rows,
  proposedWindow = null,
  onSelectWindow,
  workingStartMinute = 8 * 60,
  workingEndMinute = 18 * 60,
  stepMinutes = 15,
  labels,
  loading = false,
  truncatedNote = null,
  testId = "availability-timeline",
}: AvailabilityTimelineProps) {
  const proposedOutsideWorkingHours = Boolean(
    proposedWindow &&
    (proposedWindow.startMinute < workingStartMinute ||
      proposedWindow.endMinute > workingEndMinute),
  );
  const [manualFullDay, setManualFullDay] = useState(false);
  const showFullDay = manualFullDay || proposedOutsideWorkingHours;

  const rangeStart = showFullDay ? 0 : workingStartMinute;
  const rangeEnd = showFullDay ? MINUTES_PER_DAY : workingEndMinute;
  const totalMinutes = Math.max(60, rangeEnd - rangeStart);

  const hourTicks = useMemo(() => {
    const startHour = Math.floor(rangeStart / 60);
    const endHour = Math.ceil(rangeEnd / 60);
    const ticks: number[] = [];
    for (let hour = startHour; hour <= endHour; hour += 1) {
      ticks.push(hour);
    }
    return ticks;
  }, [rangeEnd, rangeStart]);

  const toPercent = (minute: number) =>
    ((clamp(minute, rangeStart, rangeEnd) - rangeStart) / totalMinutes) * 100;

  const shiftProposedWindow = (nextStartMinute: number) => {
    if (!onSelectWindow || !proposedWindow) return;
    const duration = Math.max(
      stepMinutes,
      proposedWindow.endMinute - proposedWindow.startMinute,
    );
    const snapped = Math.round(nextStartMinute / stepMinutes) * stepMinutes;
    const maxStart = Math.max(0, MINUTES_PER_DAY - duration);
    const clampedStart = clamp(snapped, 0, maxStart);
    onSelectWindow({
      startMinute: clampedStart,
      endMinute: Math.min(MINUTES_PER_DAY, clampedStart + duration),
    });
  };

  const handleTrackClick = (event: MouseEvent<HTMLDivElement>) => {
    if (!onSelectWindow || !proposedWindow) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const ratio = clamp((event.clientX - rect.left) / rect.width, 0, 1);
    const clickedMinute = rangeStart + ratio * totalMinutes;
    shiftProposedWindow(clickedMinute);
  };

  const handleTrackKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!onSelectWindow || !proposedWindow) return;
    const delta = event.shiftKey ? 60 : stepMinutes;
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      shiftProposedWindow(proposedWindow.startMinute - delta);
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      shiftProposedWindow(proposedWindow.startMinute + delta);
    } else if (event.key === "Home") {
      event.preventDefault();
      shiftProposedWindow(rangeStart);
    } else if (event.key === "End") {
      event.preventDefault();
      const duration = Math.max(
        stepMinutes,
        proposedWindow.endMinute - proposedWindow.startMinute,
      );
      shiftProposedWindow(rangeEnd - duration);
    }
  };

  const proposedOverlay =
    proposedWindow &&
    overlaps(
      proposedWindow.startMinute,
      proposedWindow.endMinute,
      rangeStart,
      rangeEnd,
    )
      ? {
          left: toPercent(proposedWindow.startMinute),
          width: Math.max(
            1,
            toPercent(proposedWindow.endMinute) -
              toPercent(proposedWindow.startMinute),
          ),
        }
      : null;

  return (
    <Box
      className="myoxus-availability-timeline"
      data-testid={testId}
      data-myoxus-ui-role="availability-timeline"
    >
      <Group justify="space-between" align="center" gap="xs" wrap="wrap">
        <Group gap="xs" align="baseline" wrap="wrap">
          <MyoxusText typographySlot="dense-label">{dateLabel}</MyoxusText>
          {timezoneLabel ? (
            <MyoxusText tone="secondary" typographySlot="caption">
              {timezoneLabel}
            </MyoxusText>
          ) : null}
        </Group>
        <Button
          size="compact"
          variant="plain"
          disabled={proposedOutsideWorkingHours}
          onClick={() => setManualFullDay((prev) => !prev)}
          data-testid="availability-timeline-range-toggle"
        >
          {showFullDay
            ? labels.workingHoursToggleLabel
            : labels.fullDayToggleLabel}
        </Button>
      </Group>

      {loading ? (
        <Stack gap="xs" data-testid="availability-timeline-loading">
          <Skeleton height="2.5rem" />
          <Skeleton height="2.5rem" />
          <Skeleton height="2.5rem" />
        </Stack>
      ) : rows.length === 0 ? (
        <MyoxusText
          tone="secondary"
          typographySlot="body-small"
          data-testid="availability-timeline-empty"
        >
          {labels.emptyLabel}
        </MyoxusText>
      ) : (
        <Scrollable.Root>
          <Scrollable.Viewport scrollbars="x">
            <div
              role="grid"
              aria-label={labels.gridAriaLabel}
              className="myoxus-availability-timeline-grid"
              data-full-day={showFullDay ? "true" : "false"}
            >
              <div
                role="row"
                className="myoxus-availability-timeline-row myoxus-availability-timeline-header-row"
              >
                <div
                  role="columnheader"
                  className="myoxus-availability-timeline-person-cell"
                >
                  <MyoxusText tone="secondary" typographySlot="label-compact">
                    {labels.personColumnLabel}
                  </MyoxusText>
                </div>
                <div
                  role="columnheader"
                  className="myoxus-availability-timeline-header-track"
                >
                  {hourTicks.slice(0, -1).map((hour, index) => {
                    const leftPct =
                      ((hour * 60 - rangeStart) / totalMinutes) * 100;
                    // Render every 2nd hour label so 08:00/10:00/... never collide on desktop rails.
                    const showLabel = index % 2 === 0;
                    return (
                      <div key={hour}>
                        {index > 0 ? (
                          <div
                            className="myoxus-availability-timeline-hour-line"
                            style={{ left: `${leftPct}%` }}
                          />
                        ) : null}
                        {showLabel ? (
                          <span
                            className="myoxus-availability-timeline-hour-label"
                            style={{ left: `${leftPct}%` }}
                          >
                            {labels.formatHour(hour)}
                          </span>
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              </div>

              {rows.map((row) => {
                const visibleBlocks = row.blocks.filter((block) =>
                  overlaps(
                    block.startMinute,
                    block.endMinute,
                    rangeStart,
                    rangeEnd,
                  ),
                );
                const rowHasConflict = Boolean(
                  proposedWindow &&
                  row.blocks.some((block) =>
                    overlaps(
                      block.startMinute,
                      block.endMinute,
                      proposedWindow.startMinute,
                      proposedWindow.endMinute,
                    ),
                  ),
                );
                const interactive = Boolean(onSelectWindow && proposedWindow);
                const cellLabel = proposedWindow
                  ? `${row.name} — ${labels.proposedLabel}: ${labels.formatRange(
                      proposedWindow.startMinute,
                      proposedWindow.endMinute,
                    )}${rowHasConflict ? ` (${labels.conflictLabel})` : ""}`
                  : row.name;

                return (
                  <div
                    key={row.id}
                    role="row"
                    className="myoxus-availability-timeline-row"
                    data-conflict={rowHasConflict ? "true" : "false"}
                    data-testid={`availability-timeline-row-${row.id}`}
                  >
                    <div
                      role="rowheader"
                      className="myoxus-availability-timeline-person-cell"
                    >
                      <Avatar name={row.name} url={row.avatarUrl} size="xs" />
                      <Stack gap={0} flex={1} miw={0}>
                        <MyoxusText typographySlot="body-small" truncate>
                          {row.name}
                        </MyoxusText>
                      </Stack>
                      <Tooltip content={row.coverageLabel}>
                        <Box
                          component="span"
                          role="img"
                          tabIndex={0}
                          aria-label={row.coverageLabel}
                          data-testid={`availability-coverage-${row.id}`}
                          data-coverage={row.coverage}
                          display="inline-flex"
                          style={{ flexShrink: 0 }}
                        >
                          <CoverageIcon coverage={row.coverage} />
                        </Box>
                      </Tooltip>
                    </div>

                    <div
                      role="gridcell"
                      tabIndex={interactive ? 0 : undefined}
                      aria-label={cellLabel}
                      className="myoxus-availability-timeline-track"
                      data-interactive={interactive ? "true" : "false"}
                      data-testid={`availability-timeline-track-${row.id}`}
                      onClick={interactive ? handleTrackClick : undefined}
                      onKeyDown={interactive ? handleTrackKeyDown : undefined}
                    >
                      {hourTicks.slice(1, -1).map((hour) => (
                        <div
                          key={hour}
                          className="myoxus-availability-timeline-hour-line"
                          style={{
                            left: `${((hour * 60 - rangeStart) / totalMinutes) * 100}%`,
                          }}
                        />
                      ))}

                      {visibleBlocks.map((block) => {
                        const left = toPercent(block.startMinute);
                        const width = Math.max(
                          1.2,
                          toPercent(block.endMinute) - left,
                        );
                        const blockConflict = Boolean(
                          proposedWindow &&
                          overlaps(
                            block.startMinute,
                            block.endMinute,
                            proposedWindow.startMinute,
                            proposedWindow.endMinute,
                          ),
                        );
                        const timeRange = labels.formatRange(
                          block.startMinute,
                          block.endMinute,
                        );
                        // Privacy invariant: anonymized blocks MUST NEVER display a title.
                        const visibleTitle =
                          block.kind === "known" && block.title?.trim()
                            ? block.title.trim()
                            : labels.busyLabel;
                        const tooltipContent = `${visibleTitle} · ${timeRange}`;

                        return (
                          <Tooltip key={block.id} content={tooltipContent}>
                            <div
                              className="myoxus-availability-timeline-block"
                              data-kind={block.kind}
                              data-tentative={
                                block.tentative ? "true" : "false"
                              }
                              data-conflict={blockConflict ? "true" : "false"}
                              data-testid={`availability-block-${block.id}`}
                              style={{ left: `${left}%`, width: `${width}%` }}
                            >
                              {width >= 9 ? (
                                <span className="myoxus-availability-timeline-block-label">
                                  {visibleTitle}
                                </span>
                              ) : null}
                            </div>
                          </Tooltip>
                        );
                      })}

                      {proposedOverlay ? (
                        <div
                          aria-hidden="true"
                          className="myoxus-availability-timeline-proposed"
                          data-conflict={rowHasConflict ? "true" : "false"}
                          data-testid={`availability-proposed-${row.id}`}
                          style={{
                            left: `${proposedOverlay.left}%`,
                            width: `${proposedOverlay.width}%`,
                          }}
                        />
                      ) : null}
                    </div>
                  </div>
                );
              })}
            </div>
          </Scrollable.Viewport>
        </Scrollable.Root>
      )}

      {truncatedNote ? (
        <MyoxusText
          tone="secondary"
          typographySlot="caption"
          data-testid="availability-timeline-truncated"
        >
          {truncatedNote}
        </MyoxusText>
      ) : null}
    </Box>
  );
}
