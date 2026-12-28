// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

/**
 * Shared responsive `rem`-based popover widths and label truncation bounds
 * for Diagram Studio, Flowchart Authoring, and Mermaid diagram runtimes.
 *
 * Every popover width uses `min(<N>rem, calc(100vw - 2rem))` so desktop
 * popovers preserve their exact design width while staying within narrower
 * viewports without horizontal overflow.
 */
export const DIAGRAM_POPOVER_WIDTH = {
  /** 220px at 16px root */
  xs: "min(13.75rem, calc(100vw - 2rem))",
  /** 260px at 16px root */
  compact: "min(16.25rem, calc(100vw - 2rem))",
  /** 280px at 16px root */
  sm: "min(17.5rem, calc(100vw - 2rem))",
  /** 290px at 16px root */
  smPlus: "min(18.125rem, calc(100vw - 2rem))",
  /** 300px at 16px root */
  md: "min(18.75rem, calc(100vw - 2rem))",
  /** 320px at 16px root */
  standard: "min(20rem, calc(100vw - 2rem))",
  /** 336px at 16px root */
  lg: "min(21rem, calc(100vw - 2rem))",
  /** 340px at 16px root */
  lgPlus: "min(21.25rem, calc(100vw - 2rem))",
  /** 352px at 16px root */
  wide: "min(22rem, calc(100vw - 2rem))",
  /** 360px at 16px root */
  panel: "min(22.5rem, calc(100vw - 2rem))",
  /** 368px at 16px root */
  gallery: "min(23rem, calc(100vw - 2rem))",
  /** 380px at 16px root */
  xl: "min(23.75rem, calc(100vw - 2rem))",
  /** 400px at 16px root */
  source: "min(25rem, calc(100vw - 2rem))",
  /** 420px at 16px root */
  editor: "min(26.25rem, calc(100vw - 2rem))",
  /** 440px at 16px root */
  xxl: "min(27.5rem, calc(100vw - 2rem))",
} as const;

/**
 * Shared `rem`-based label truncation bounds (`maw`) inside diagram toolbars.
 */
export const DIAGRAM_LABEL_MAW = {
  /** 100px at 16px root */
  xs: "6.25rem",
  /** 105px at 16px root */
  sm: "6.5625rem",
  /** 112px at 16px root */
  compact: "7rem",
  /** 120px at 16px root */
  md: "7.5rem",
  /** 140px at 16px root */
  lg: "8.75rem",
  /** 160px at 16px root */
  xl: "10rem",
  /** 210px at 16px root */
  wide: "13.125rem",
} as const;
