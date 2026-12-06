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
        "--myoxus-text-highlight-yellow": "#fef3a1",
        "--myoxus-text-highlight-orange": "#fedfbb",
        "--myoxus-text-highlight-foreground-orange": "#d34f0b",
      },
      dark: {
        "--myoxus-text-highlight-yellow": "#6a540f",
        "--myoxus-text-highlight-orange": "#703a15",
        "--myoxus-text-highlight-foreground-orange": "#fca863",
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

    const fills: Array<{
      fillStyle: string;
      alpha: number;
      composite: GlobalCompositeOperation;
    }> = [];
    const strokes: Array<{
      strokeStyle: string;
      alpha: number;
      composite: GlobalCompositeOperation;
    }> = [];
    const ctx = {
      save: vi.fn(),
      restore: vi.fn(),
      translate: vi.fn(),
      rotate: vi.fn(),
      beginPath: vi.fn(),
      closePath: vi.fn(),
      roundRect: vi.fn(),
      fill: vi.fn(function (this: {
        fillStyle: string;
        globalAlpha: number;
        globalCompositeOperation: GlobalCompositeOperation;
      }) {
        fills.push({
          fillStyle: this.fillStyle,
          alpha: this.globalAlpha,
          composite: this.globalCompositeOperation,
        });
      }),
      stroke: vi.fn(function (this: {
        strokeStyle: string;
        globalAlpha: number;
        globalCompositeOperation: GlobalCompositeOperation;
      }) {
        strokes.push({
          strokeStyle: this.strokeStyle,
          alpha: this.globalAlpha,
          composite: this.globalCompositeOperation,
        });
      }),
      fillStyle: "",
      strokeStyle: "",
      lineWidth: 1,
      globalAlpha: 1,
      globalCompositeOperation: "source-over" as GlobalCompositeOperation,
    } as unknown as CanvasRenderingContext2D;

    overlay.setHighlights([
      { bound: { x: 10, y: 20, w: 100, h: 40 }, active: true },
      { bound: { x: 200, y: 20, w: 80, h: 30 }, rotate: 15, active: false },
    ]);
    expect(refresh).toHaveBeenCalledTimes(1);

    overlay.render(ctx);
    // Light theme composites opaque server highlight tokens via `multiply` so
    // underlying canvas text stays crisp, painting inactive before active.
    expect(fills).toEqual([
      { fillStyle: "#fef3a1", alpha: 0.72, composite: "multiply" },
      { fillStyle: "#fedfbb", alpha: 0.88, composite: "multiply" },
    ]);
    expect(strokes).toEqual([
      { strokeStyle: "#d34f0b", alpha: 0.6, composite: "source-over" },
      { strokeStyle: "#d34f0b", alpha: 1, composite: "source-over" },
    ]);

    // Theme change refreshes colors & switches fill compositing to `screen`
    theme$.value = "dark";
    expect(refresh).toHaveBeenCalledTimes(2);
    fills.length = 0;
    strokes.length = 0;
    overlay.render(ctx);
    expect(fills).toEqual([
      { fillStyle: "#6a540f", alpha: 0.55, composite: "screen" },
      { fillStyle: "#703a15", alpha: 0.78, composite: "screen" },
    ]);
    expect(strokes).toEqual([
      { strokeStyle: "#fca863", alpha: 0.6, composite: "source-over" },
      { strokeStyle: "#fca863", alpha: 1, composite: "source-over" },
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
