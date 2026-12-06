// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { effect } from "@preact/signals-core";
import { Overlay } from "@virgultum/canvas-runtime/surface";
import type { IBound } from "@virgultum/core/primitives/gfx";
import type { GfxController } from "@virgultum/core/runtime/gfx";
import { ThemeProvider } from "@virgultum/core/services";

export interface SearchHighlightItem {
  readonly bound: IBound;
  readonly rotate?: number;
  readonly active: boolean;
}

/**
 * Non-CRDT canvas overlay painting Find & Replace match highlights on Edgeless
 * elements using server-owned `--myoxus-text-highlight-*` theme tokens.
 */
export class SearchHighlightOverlay extends Overlay {
  static override overlayName = "search-highlight";

  private _items: readonly SearchHighlightItem[] = [];
  private _matchFill = "";
  private _activeFill = "";
  private _activeBorder = "";
  private _isDarkTheme = false;
  private _themeDisposer: (() => void) | null = null;
  private _themeRafId: number | null = null;

  constructor(gfx: GfxController) {
    super(gfx);
    this._readThemeColors();
    this._setupThemeListener();
  }

  private _readThemeColors(): void {
    const themeService = this.gfx.std.getOptional(ThemeProvider);
    if (themeService) {
      this._isDarkTheme = themeService.theme$.value === "dark";
    }
    const host = this.gfx.std.host;
    if (!host || typeof getComputedStyle !== "function") return;
    const style = getComputedStyle(host);
    this._matchFill = style
      .getPropertyValue("--myoxus-text-highlight-yellow")
      .trim();
    this._activeFill = style
      .getPropertyValue("--myoxus-text-highlight-orange")
      .trim();
    this._activeBorder = style
      .getPropertyValue("--myoxus-text-highlight-foreground-orange")
      .trim();
  }

  private _setupThemeListener(): void {
    const themeService = this.gfx.std.getOptional(ThemeProvider);
    if (!themeService) return;
    this._themeDisposer = effect(() => {
      void themeService.theme$.value;
      this._readThemeColors();
      if (this._items.length > 0) {
        this._renderer?.refresh();
      }
      // Also re-read after the next paint in case theme CSS custom properties
      // commit to the host element asynchronously after the signal flips.
      if (typeof requestAnimationFrame === "function") {
        if (
          this._themeRafId !== null &&
          typeof cancelAnimationFrame === "function"
        ) {
          cancelAnimationFrame(this._themeRafId);
        }
        this._themeRafId = requestAnimationFrame(() => {
          this._themeRafId = null;
          this._readThemeColors();
          if (this._items.length > 0) {
            this._renderer?.refresh();
          }
        });
      }
    });
  }

  setHighlights(items: readonly SearchHighlightItem[]): void {
    this._items = items;
    this._renderer?.refresh();
  }

  override clear(): void {
    if (this._items.length === 0) return;
    this._items = [];
    this._renderer?.refresh();
  }

  override dispose(): void {
    if (
      this._themeRafId !== null &&
      typeof cancelAnimationFrame === "function"
    ) {
      cancelAnimationFrame(this._themeRafId);
      this._themeRafId = null;
    }
    this._themeDisposer?.();
    this._themeDisposer = null;
    this._items = [];
    if (!this._renderer) return;
    this._renderer.removeOverlay(this);
    this._renderer = null;
  }

  override render(ctx: CanvasRenderingContext2D): void {
    if (this._items.length === 0) return;
    const zoom = this.gfx.viewport.zoom || 1;
    const pad = 4 / zoom;
    const radius = 4 / zoom;

    const drawItem = (item: SearchHighlightItem) => {
      const { x, y, w, h } = item.bound;
      const rw = Math.max(w, 8 / zoom) + pad * 2;
      const rh = Math.max(h, 8 / zoom) + pad * 2;
      const cx = x + w / 2;
      const cy = y + h / 2;

      ctx.save();
      ctx.translate(cx, cy);
      if (item.rotate) {
        ctx.rotate((item.rotate * Math.PI) / 180);
      }

      ctx.beginPath();
      if (typeof ctx.roundRect === "function") {
        ctx.roundRect(-rw / 2, -rh / 2, rw, rh, radius);
      } else {
        ctx.rect(-rw / 2, -rh / 2, rw, rh);
      }

      // Theme highlight tokens (`--myoxus-text-highlight-*`) are opaque colors.
      // Composite non-destructively over canvas text: `multiply` keeps dark text
      // razor-sharp in light mode, while `screen` preserves bright text in dark mode.
      const fill = item.active ? this._activeFill : this._matchFill;
      if (fill) {
        ctx.globalCompositeOperation = this._isDarkTheme
          ? "screen"
          : "multiply";
        ctx.globalAlpha = this._isDarkTheme
          ? item.active
            ? 0.78
            : 0.55
          : item.active
            ? 0.88
            : 0.72;
        ctx.fillStyle = fill;
        ctx.fill();
      }

      if (this._activeBorder) {
        ctx.globalCompositeOperation = "source-over";
        ctx.globalAlpha = item.active ? 1 : 0.6;
        ctx.strokeStyle = this._activeBorder;
        ctx.lineWidth = (item.active ? 2.5 : 1.25) / zoom;
        ctx.stroke();
      }

      ctx.closePath();
      ctx.restore();
    };

    // Paint inactive matches first so the active match always sits cleanly on top.
    for (const item of this._items) {
      if (!item.active) drawItem(item);
    }
    for (const item of this._items) {
      if (item.active) drawItem(item);
    }
  }
}
