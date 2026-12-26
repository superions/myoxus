// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { TodayIcon, TomorrowIcon, YesterdayIcon } from "@myoxus/icons/react";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, render } from "@testing-library/react";
import dayjs from "dayjs";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  formatLocalizedJournalWeekday,
  VirgultumEditorJournalDocTitleUI,
} from "./journal-doc-title";

const mockLanguage = vi.hoisted(() => ({ current: "de" }));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () => ({ language: mockLanguage.current }),
  i18nTime: (date?: string) => date ?? "",
}));

afterEach(() => {
  cleanup();
  mockLanguage.current = "de";
});

describe("VirgultumEditorJournalDocTitleUI", () => {
  test("renders page-title h1 and localized weekday badge for both today and past dates", () => {
    const todayStr = dayjs().format("YYYY-MM-DD");
    const expectedTodayDe = new Intl.DateTimeFormat("de", {
      weekday: "long",
    }).format(dayjs(todayStr).toDate());

    const renderedToday = render(
      <MyoxusUIProvider env="test">
        <VirgultumEditorJournalDocTitleUI date={todayStr} />
      </MyoxusUIProvider>,
    );

    const h1 = renderedToday.getByTestId("date");
    expect(h1.tagName).toBe("H1");
    expect(h1.getAttribute("data-myoxus-ui-role")).toBe(
      "typography:title:page-title",
    );
    const dayTag = renderedToday.container.querySelector(
      '[data-myoxus-ui-role="journal-document-day-tag"]',
    );
    expect(dayTag?.textContent).toBe(expectedTodayDe);

    cleanup();
    const pastStr = "2026-04-06"; // Monday
    for (const [locale, expected] of [
      ["en", "Monday"],
      ["de", "Montag"],
      ["fr", "lundi"],
      ["es", "lunes"],
    ] as const) {
      mockLanguage.current = locale;
      const renderedPast = render(
        <MyoxusUIProvider env="test">
          <VirgultumEditorJournalDocTitleUI date={pastStr} />
        </MyoxusUIProvider>,
      );
      expect(
        renderedPast.container.querySelector(
          '[data-myoxus-ui-role="journal-document-day-tag"]',
        )?.textContent,
      ).toBe(expected);
      cleanup();
    }
  });

  test("guards empty, invalid date strings, and invalid locale tags cleanly", () => {
    expect(formatLocalizedJournalWeekday("", "de")).toBeNull();
    expect(formatLocalizedJournalWeekday(undefined, "de")).toBeNull();
    expect(formatLocalizedJournalWeekday("not-a-date", "de")).toBeNull();
    const fallbackWeekday = formatLocalizedJournalWeekday(
      "2026-04-06",
      "not_a_valid_locale",
    );
    expect(typeof fallbackWeekday).toBe("string");
    expect(fallbackWeekday!.length).toBeGreaterThan(0);

    const rendered = render(
      <MyoxusUIProvider env="test">
        <VirgultumEditorJournalDocTitleUI date="not-a-date" />
      </MyoxusUIProvider>,
    );
    expect(
      rendered.container.querySelector(
        '[data-myoxus-ui-role="journal-document-day-tag"]',
      ),
    ).toBeNull();
  });

  test("maps YesterdayIcon and TomorrowIcon to distinct calendar glyphs rather than directional arrows", () => {
    const rendered = render(
      <>
        <span data-testid="yesterday">
          <YesterdayIcon />
        </span>
        <span data-testid="today">
          <TodayIcon />
        </span>
        <span data-testid="tomorrow">
          <TomorrowIcon />
        </span>
      </>,
    );

    const paths = (id: string) =>
      [...rendered.getByTestId(id).querySelectorAll("path")].map((p) =>
        p.getAttribute("d"),
      );

    // Every journal icon must be a calendar glyph (header divider + top pins),
    // never a directional arrow (e.g. M5 12l14 0).
    for (const id of ["yesterday", "today", "tomorrow"]) {
      const ds = paths(id);
      expect(ds.some((d) => /^M[34] 11h16$/.test(d ?? ""))).toBe(true);
      expect(ds.some((d) => /^M1[56] 3v4$/.test(d ?? ""))).toBe(true);
      expect(ds).not.toContain("M5 12l14 0");
    }
    expect(paths("yesterday")).not.toEqual(paths("tomorrow"));
    expect(paths("yesterday")).not.toEqual(paths("today"));
    expect(paths("tomorrow")).not.toEqual(paths("today"));
  });
});
