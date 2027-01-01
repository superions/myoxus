// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import {
  AvailabilityTimeline,
  type AvailabilityTimelineLabels,
  type AvailabilityTimelineRow,
} from "./availability-timeline";
import { MyoxusUIProvider } from "./provider";

const originalMatchMedia = window.matchMedia;

const LABELS: AvailabilityTimelineLabels = {
  gridAriaLabel: "Participant availability",
  personColumnLabel: "Participant",
  busyLabel: "Busy",
  proposedLabel: "Proposed time",
  conflictLabel: "Conflict",
  fullDayToggleLabel: "Full day (24h)",
  workingHoursToggleLabel: "Working hours (08:00–18:00)",
  emptyLabel: "No participants selected",
  formatHour: (hour) => `${String(hour).padStart(2, "0")}:00`,
  formatRange: (s, e) =>
    `${String(Math.floor(s / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}–${String(Math.floor(e / 60)).padStart(2, "0")}:${String(e % 60).padStart(2, "0")}`,
};

const ROWS: AvailabilityTimelineRow[] = [
  {
    id: "alice",
    name: "Alice",
    coverage: "full",
    coverageLabel: "Myoxus & external calendar",
    blocks: [
      {
        id: "known-1",
        startMinute: 9 * 60,
        endMinute: 10 * 60,
        kind: "known",
        title: "Sprint Planning",
      },
    ],
  },
  {
    id: "bobby",
    name: "Bobby",
    coverage: "partial-private",
    coverageLabel: "Myoxus only (external calendar private)",
    blocks: [
      {
        id: "anon-1",
        startMinute: 11 * 60,
        endMinute: 12 * 60,
        kind: "anonymized",
        title: "SECRET EXTERNAL TITLE MUST NEVER APPEAR",
      },
    ],
  },
];

describe("AvailabilityTimeline", () => {
  beforeEach(() => {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        addEventListener: vi.fn(),
        addListener: vi.fn(),
        dispatchEvent: vi.fn(),
        matches: false,
        media: query,
        onchange: null,
        removeEventListener: vi.fn(),
        removeListener: vi.fn(),
      })),
      writable: true,
    });
  });

  afterEach(() => {
    cleanup();
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: originalMatchMedia,
      writable: true,
    });
  });

  test("renders ARIA grid, masks anonymized block titles, and marks conflicting rows", () => {
    render(
      <MyoxusUIProvider>
        <AvailabilityTimeline
          dateLabel="Tuesday, 29 Dec 2026"
          timezoneLabel="Europe/Berlin"
          rows={ROWS}
          proposedWindow={{ startMinute: 9 * 60 + 30, endMinute: 10 * 60 + 15 }}
          labels={LABELS}
        />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByRole("grid", { name: "Participant availability" }),
    ).not.toBeNull();
    expect(screen.getByText("Sprint Planning")).not.toBeNull();
    expect(screen.queryByText(/SECRET EXTERNAL TITLE/)).toBeNull();
    expect(
      screen.getByTestId("availability-block-anon-1").textContent,
    ).toContain("Busy");
    expect(
      screen
        .getByTestId("availability-timeline-row-alice")
        .getAttribute("data-conflict"),
    ).toBe("true");
    expect(
      screen
        .getByTestId("availability-timeline-row-bobby")
        .getAttribute("data-conflict"),
    ).toBe("false");
  });

  test("retimes proposed window via keyboard arrows and pointer click while preserving duration", async () => {
    const user = userEvent.setup();
    const onSelectWindow = vi.fn();

    render(
      <MyoxusUIProvider>
        <AvailabilityTimeline
          dateLabel="Tuesday, 29 Dec 2026"
          rows={ROWS}
          proposedWindow={{ startMinute: 10 * 60, endMinute: 10 * 60 + 45 }}
          onSelectWindow={onSelectWindow}
          labels={LABELS}
        />
      </MyoxusUIProvider>,
    );

    const track = screen.getByTestId("availability-timeline-track-alice");
    track.focus();
    await user.keyboard("{ArrowRight}");
    expect(onSelectWindow).toHaveBeenLastCalledWith({
      startMinute: 10 * 60 + 15,
      endMinute: 11 * 60,
    });

    await user.keyboard("{Shift>}{ArrowLeft}{/Shift}");
    expect(onSelectWindow).toHaveBeenLastCalledWith({
      startMinute: 9 * 60,
      endMinute: 9 * 60 + 45,
    });

    // Pointer click at 50% of 08:00..18:00 track => 13:00 (780m), preserving 45m duration
    vi.spyOn(track, "getBoundingClientRect").mockReturnValue({
      left: 0,
      width: 600,
      top: 0,
      bottom: 40,
      right: 600,
      height: 40,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });
    fireEvent.click(track, { clientX: 300 });
    expect(onSelectWindow).toHaveBeenLastCalledWith({
      startMinute: 13 * 60,
      endMinute: 13 * 60 + 45,
    });
  });

  test("toggles between working hours and full 24h day view", async () => {
    const user = userEvent.setup();

    render(
      <MyoxusUIProvider>
        <AvailabilityTimeline
          dateLabel="Tuesday, 29 Dec 2026"
          rows={ROWS}
          labels={LABELS}
        />
      </MyoxusUIProvider>,
    );

    const grid = screen.getByRole("grid");
    expect(grid.getAttribute("data-full-day")).toBe("false");
    expect(
      screen.getByTestId("availability-coverage-alice").getAttribute("role"),
    ).toBe("img");

    await user.click(screen.getByTestId("availability-timeline-range-toggle"));
    expect(grid.getAttribute("data-full-day")).toBe("true");
  });

  test("locks full-day view and disables toggle when proposed window is outside working hours", () => {
    render(
      <MyoxusUIProvider>
        <AvailabilityTimeline
          dateLabel="Tuesday, 29 Dec 2026"
          rows={ROWS}
          proposedWindow={{ startMinute: 20 * 60, endMinute: 21 * 60 }}
          labels={LABELS}
        />
      </MyoxusUIProvider>,
    );

    expect(screen.getByRole("grid").getAttribute("data-full-day")).toBe("true");
    expect(
      (
        screen.getByTestId(
          "availability-timeline-range-toggle",
        ) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
  });
});
