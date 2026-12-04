// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { signal } from "@preact/signals-core";
import type { GfxController } from "@virgultum/core/runtime/gfx";
import { ThemeProvider } from "@virgultum/core/services";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SearchHighlightOverlay } from "../search-highlight-overlay";

describe("SearchHighlightOverlay", () => {
  const originalGetComputedStyle = globalThis.getComputedStyle;

  afterEach(() => {
    globalThis.getComputedStyle = originalGetComputedStyle;
  });

  it("reads server theme highlight tokens, refreshes on theme change, renders inactive before active, and clears cleanly", () => {
    const theme$ = signal<"light" | "dark">("light");
    const themeMap: Record<"light" | "dark", Record<string, string>> = {
      light: {
        "--myoxus-text-highlight-yellow": "rgba(255, 235, 59, 0.4)",
        "--myoxus-text-highlight-orange": "rgba(255, 152, 0, 0.55)",
        "--myoxus-text-highlight-foreground-orange": "#d97706",
      },
      dark: {
        "--myoxus-text-highlight-yellow": "rgba(250, 204, 21, 0.3)",
        "--myoxus-text-highlight-orange": "rgba(251, 146, 60, 0.45)",
        "--myoxus-text-highlight-foreground-orange": "#fb923c",
      },
    };

    globalThis.getComputedStyle = vi.fn(() => ({
      getPropertyValue: (name: string) => themeMap[theme$.value][name] ?? "",
    })) as unknown as typeof getComputedStyle;

    const refresh = vi.fn();
    const removeOverlay = vi.fn();
    const gfx = {
      viewport: { zoom: 2 },
      std: {
        host: {},
        getOptional: (token: unknown) =>
          token === ThemeProvider ? { theme$ } : null,
      },
    } as unknown as GfxController;

    const overlay = new SearchHighlightOverlay(gfx);
    overlay.setRenderer({ refresh, removeOverlay } as never);

    const fills: string[] = [];
    const strokes: string[] = [];
    const ctx = {
      save: vi.fn(),
      restore: vi.fn(),
      translate: vi.fn(),
      rotate: vi.fn(),
      beginPath: vi.fn(),
      closePath: vi.fn(),
      roundRect: vi.fn(),
      fill: vi.fn(function (this: { fillStyle: string }) {
        fills.push(this.fillStyle);
      }),
      stroke: vi.fn(function (this: { strokeStyle: string }) {
        strokes.push(this.strokeStyle);
      }),
      fillStyle: "",
      strokeStyle: "",
      lineWidth: 1,
      globalAlpha: 1,
    } as unknown as CanvasRenderingContext2D;

    overlay.setHighlights([
      { bound: { x: 10, y: 20, w: 100, h: 40 }, active: true },
      { bound: { x: 200, y: 20, w: 80, h: 30 }, rotate: 15, active: false },
    ]);
    expect(refresh).toHaveBeenCalledTimes(1);

    overlay.render(ctx);
    // Inactive match painted first, active match painted on top
    expect(fills).toEqual([
      "rgba(255, 235, 59, 0.4)",
      "rgba(255, 152, 0, 0.55)",
    ]);
    expect(strokes).toEqual(["#d97706", "#d97706"]);

    // Theme change refreshes colors & renderer
    theme$.value = "dark";
    expect(refresh).toHaveBeenCalledTimes(2);
    fills.length = 0;
    overlay.render(ctx);
    expect(fills).toEqual([
      "rgba(250, 204, 21, 0.3)",
      "rgba(251, 146, 60, 0.45)",
    ]);

    // Clear removes all items and triggers refresh; render becomes a no-op
    overlay.clear();
    expect(refresh).toHaveBeenCalledTimes(3);
    fills.length = 0;
    overlay.render(ctx);
    expect(fills).toEqual([]);

    overlay.dispose();
    expect(removeOverlay).toHaveBeenCalledWith(overlay);
  });
});
