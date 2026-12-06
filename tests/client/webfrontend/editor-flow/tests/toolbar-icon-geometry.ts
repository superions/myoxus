// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { expect, type Page } from "@playwright/test";

export const CANVAS_DOCK_ILLUSTRATED_TOOL_IDS = [
  "canvas-note",
  "canvas-pen",
  "canvas-eraser",
  "canvas-shape",
] as const;

export interface UniformToolbarIconsOptions {
  containerSelector: string;
  referenceTestId?: string;
  excludeTestIds?: readonly string[];
  minIconPx?: number;
  maxIconPx?: number;
  maxButtonHeightDeltaPx?: number;
}

interface ButtonIconMeasurement {
  testid: string;
  ariaLabel: string;
  btnHeight: number;
  svgs: Array<{
    width: number;
    height: number;
    minTransformScale: number;
  }>;
}

/**
 * Verifies that all non-excluded icon/menu buttons inside a toolbar share
 * uniform control heights, crisp square icon bounds, and zero CSS scale
 * shrinkage hacks.
 */
export async function assertUniformToolbarIcons(
  page: Page,
  {
    containerSelector,
    referenceTestId,
    excludeTestIds = [],
    minIconPx = 18,
    maxIconPx = 24,
    maxButtonHeightDeltaPx = 2,
  }: UniformToolbarIconsOptions,
): Promise<void> {
  if (referenceTestId) {
    await expect(
      page.locator(containerSelector).getByTestId(referenceTestId),
      `Reference toolbar button "${referenceTestId}" in "${containerSelector}" must be visible`,
    ).toBeVisible();
  } else {
    await expect(
      page.locator(`${containerSelector} button`).first(),
      `Toolbar container "${containerSelector}" must contain visible buttons`,
    ).toBeVisible();
  }

  const measurements = await page.evaluate(
    ({ selector, excluded }) => {
      const container = document.querySelector(selector);
      if (!container) return null;
      const excludedSet = new Set(excluded);

      const parseMinScale = (transform: string): number => {
        if (!transform || transform === "none") return 1;
        const m2d = transform.match(/^matrix\(([^)]+)\)$/);
        if (m2d) {
          const [a, b, c, d] = m2d[1].split(",").map(Number);
          return Math.min(Math.hypot(a, b), Math.hypot(c, d));
        }
        const m3d = transform.match(/^matrix3d\(([^)]+)\)$/);
        if (m3d) {
          const vals = m3d[1].split(",").map(Number);
          return Math.min(
            Math.hypot(vals[0], vals[1], vals[2]),
            Math.hypot(vals[4], vals[5], vals[6]),
          );
        }
        return 1;
      };

      const buttons = Array.from(container.querySelectorAll("button"));
      const results: ButtonIconMeasurement[] = [];
      for (const btn of buttons) {
        const testid = btn.getAttribute("data-testid") ?? "";
        if (testid && excludedSet.has(testid)) continue;
        const br = btn.getBoundingClientRect();
        if (br.width <= 0 || br.height <= 0) continue;

        const svgs = Array.from(btn.querySelectorAll("svg"))
          .map((svg) => {
            const sr = svg.getBoundingClientRect();
            let minScale = 1;
            let cursor: Element | null = svg;
            while (cursor && cursor !== btn.parentElement) {
              minScale = Math.min(
                minScale,
                parseMinScale(window.getComputedStyle(cursor).transform),
              );
              cursor = cursor.parentElement;
            }
            return {
              width: Math.round(sr.width * 10) / 10,
              height: Math.round(sr.height * 10) / 10,
              minTransformScale: Math.round(minScale * 1000) / 1000,
            };
          })
          .filter((entry) => entry.width > 0 || entry.height > 0);

        results.push({
          testid,
          ariaLabel: btn.getAttribute("aria-label") ?? "",
          btnHeight: Math.round(br.height * 10) / 10,
          svgs,
        });
      }
      return results;
    },
    { selector: containerSelector, excluded: [...excludeTestIds] },
  );

  expect(
    measurements,
    `Toolbar container "${containerSelector}" must be mounted`,
  ).not.toBeNull();
  expect(
    measurements!.length,
    `Toolbar container "${containerSelector}" must contain visible buttons`,
  ).toBeGreaterThan(0);

  const reference = referenceTestId
    ? measurements!.find((item) => item.testid === referenceTestId)
    : measurements![0];
  expect(
    reference,
    `Reference toolbar button "${referenceTestId ?? measurements![0]?.testid}" must be visible`,
  ).toBeDefined();

  for (const item of measurements!) {
    const label = item.testid || item.ariaLabel || "<unnamed-button>";
    expect(
      Math.abs(item.btnHeight - reference!.btnHeight),
      `${label}: button height ${item.btnHeight}px drifted from reference ${reference!.btnHeight}px`,
    ).toBeLessThanOrEqual(maxButtonHeightDeltaPx);
    expect(
      item.svgs.length,
      `${label}: expected at least one visible SVG icon`,
    ).toBeGreaterThan(0);
    for (const svg of item.svgs) {
      expect(
        svg.minTransformScale,
        `${label}: forbidden CSS transform scale (${svg.minTransformScale}) detected on icon`,
      ).toBeGreaterThanOrEqual(0.9);
      expect(
        svg.width,
        `${label}: icon width ${svg.width}px outside [${minIconPx}, ${maxIconPx}]`,
      ).toBeGreaterThanOrEqual(minIconPx);
      expect(
        svg.width,
        `${label}: icon width ${svg.width}px outside [${minIconPx}, ${maxIconPx}]`,
      ).toBeLessThanOrEqual(maxIconPx);
      expect(
        svg.height,
        `${label}: icon height ${svg.height}px outside [${minIconPx}, ${maxIconPx}]`,
      ).toBeGreaterThanOrEqual(minIconPx);
      expect(
        svg.height,
        `${label}: icon height ${svg.height}px outside [${minIconPx}, ${maxIconPx}]`,
      ).toBeLessThanOrEqual(maxIconPx);
      expect(
        Math.abs(svg.width - svg.height),
        `${label}: icon aspect distorted (${svg.width}×${svg.height}px)`,
      ).toBeLessThanOrEqual(1.5);
    }
  }
}

export async function assertCanvasDockUniformIcons(page: Page): Promise<void> {
  await assertUniformToolbarIcons(page, {
    containerSelector: "edgeless-toolbar-widget",
    referenceTestId: "canvas-pointer",
    excludeTestIds: CANVAS_DOCK_ILLUSTRATED_TOOL_IDS,
  });
}
