// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";

export const WCAG_21_AA_TAGS = [
  "wcag2a",
  "wcag2aa",
  "wcag21a",
  "wcag21aa",
] as const;

const BLOCKING_AXE_IMPACTS = new Set(["critical", "serious"]);

export interface AxeExclusion {
  /** Narrow CSS selector excluded from Axe scanning. */
  selector: string;
  /** Required inline justification explaining why this selector is exempt. */
  reason: string;
}

export interface AssertWcag21AAOptions {
  /** Optional root CSS selector passed to `AxeBuilder.include(...)`. Defaults to `"body"`. */
  include?: string;
  /** Narrowly scoped, justified exclusions (never disable rules globally). */
  exclude?: ReadonlyArray<AxeExclusion>;
  /** Assert that the page exposes exactly one semantic `<main>` landmark. */
  expectSingleMain?: boolean;
}

/**
 * Run `@axe-core/playwright` against WCAG 2.0/2.1 A & AA rules and fail on any
 * `critical` or `serious` violation.
 */
export async function assertWcag21AA(
  page: Page,
  contextLabel: string,
  options: AssertWcag21AAOptions = {},
): Promise<void> {
  if (options.expectSingleMain) {
    await expect(
      page.locator("main"),
      `${contextLabel} must expose exactly one <main> landmark`,
    ).toHaveCount(1);
  }

  let builder = new AxeBuilder({ page })
    .include(options.include ?? "body")
    .withTags([...WCAG_21_AA_TAGS]);

  for (const entry of options.exclude ?? []) {
    if (!entry.reason.trim()) {
      throw new Error(
        `Axe exclusion for "${entry.selector}" in ${contextLabel} requires an inline reason`,
      );
    }
    builder = builder.exclude(entry.selector);
  }

  const result = await builder.analyze();
  const blocking = result.violations.filter((violation) =>
    BLOCKING_AXE_IMPACTS.has(violation.impact ?? ""),
  );

  const formatted = blocking.flatMap((violation) =>
    violation.nodes.map((node) => {
      const target = node.target.join(" > ");
      const summary = (node.failureSummary ?? violation.description).replace(
        /\s+/g,
        " ",
      );
      return `${contextLabel} [${violation.impact}] ${violation.id}: ${target} :: ${summary}`;
    }),
  );

  expect(
    formatted,
    `${contextLabel} must have zero critical or serious WCAG 2.1 AA axe violations`,
  ).toEqual([]);
}
