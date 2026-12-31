// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Static OOXML highlight, theme-color, underline, and font-size lookup tables
 * matching `craft_wordmodel`. Owned inside `@virgultum/content/word-doc` so
 * `client/libs/core/src/` remains free of raw color literals.
 */

export type WordRgbTuple = readonly [number, number, number];

export type WordTextColor = "Auto" | { Rgb: [number, number, number] };

export type WordHighlightId =
  | "none"
  | "yellow"
  | "brightGreen"
  | "turquoise"
  | "pink"
  | "blue"
  | "red"
  | "darkBlue"
  | "teal"
  | "green"
  | "violet"
  | "darkRed"
  | "darkYellow"
  | "gray50"
  | "gray25"
  | "black"
  | "white";

export interface WordHighlightEntry {
  readonly id: WordHighlightId;
  readonly ooxml: string;
  readonly label: string;
  readonly hex: string;
  readonly rgb: WordRgbTuple;
}

export const WORD_HIGHLIGHT_PALETTE: readonly WordHighlightEntry[] = [
  {
    id: "none",
    ooxml: "none",
    label: "No Color",
    hex: "transparent",
    rgb: [0, 0, 0],
  },
  {
    id: "yellow",
    ooxml: "yellow",
    label: "Yellow",
    hex: "#FFFF00",
    rgb: [255, 255, 0],
  },
  {
    id: "brightGreen",
    ooxml: "green",
    label: "Bright Green",
    hex: "#00FF00",
    rgb: [0, 255, 0],
  },
  {
    id: "turquoise",
    ooxml: "cyan",
    label: "Turquoise",
    hex: "#00FFFF",
    rgb: [0, 255, 255],
  },
  {
    id: "pink",
    ooxml: "magenta",
    label: "Pink",
    hex: "#FF00FF",
    rgb: [255, 0, 255],
  },
  {
    id: "blue",
    ooxml: "blue",
    label: "Blue",
    hex: "#0000FF",
    rgb: [0, 0, 255],
  },
  { id: "red", ooxml: "red", label: "Red", hex: "#FF0000", rgb: [255, 0, 0] },
  {
    id: "darkBlue",
    ooxml: "darkBlue",
    label: "Dark Blue",
    hex: "#000080",
    rgb: [0, 0, 128],
  },
  {
    id: "teal",
    ooxml: "darkCyan",
    label: "Teal",
    hex: "#008080",
    rgb: [0, 128, 128],
  },
  {
    id: "green",
    ooxml: "darkGreen",
    label: "Green",
    hex: "#008000",
    rgb: [0, 128, 0],
  },
  {
    id: "violet",
    ooxml: "darkMagenta",
    label: "Violet",
    hex: "#800080",
    rgb: [128, 0, 128],
  },
  {
    id: "darkRed",
    ooxml: "darkRed",
    label: "Dark Red",
    hex: "#800000",
    rgb: [128, 0, 0],
  },
  {
    id: "darkYellow",
    ooxml: "darkYellow",
    label: "Dark Yellow",
    hex: "#808000",
    rgb: [128, 128, 0],
  },
  {
    id: "gray50",
    ooxml: "darkGray",
    label: "Gray-50%",
    hex: "#808080",
    rgb: [128, 128, 128],
  },
  {
    id: "gray25",
    ooxml: "lightGray",
    label: "Gray-25%",
    hex: "#C0C0C0",
    rgb: [192, 192, 192],
  },
  {
    id: "black",
    ooxml: "black",
    label: "Black",
    hex: "#000000",
    rgb: [0, 0, 0],
  },
  {
    id: "white",
    ooxml: "white",
    label: "White",
    hex: "#FFFFFF",
    rgb: [255, 255, 255],
  },
] as const;

export const WORD_HIGHLIGHT_BY_ID: ReadonlyMap<
  WordHighlightId,
  WordHighlightEntry
> = new Map(WORD_HIGHLIGHT_PALETTE.map((entry) => [entry.id, entry]));

export const WORD_HIGHLIGHT_BY_OOXML: ReadonlyMap<string, WordHighlightEntry> =
  new Map(WORD_HIGHLIGHT_PALETTE.map((entry) => [entry.ooxml, entry]));

export type WordThemeColorSlot =
  | "dk1"
  | "lt1"
  | "dk2"
  | "lt2"
  | "accent1"
  | "accent2"
  | "accent3"
  | "accent4"
  | "accent5"
  | "accent6"
  | "hlink"
  | "folHlink";

export interface WordThemeColorEntry {
  readonly slot: WordThemeColorSlot;
  readonly label: string;
  readonly hex: string;
  readonly rgb: WordRgbTuple;
}

/**
 * Standard 12-slot OOXML theme color scheme matching `craft_drawingml::Theme::default`.
 */
export const DEFAULT_WORD_THEME_COLORS: readonly WordThemeColorEntry[] = [
  {
    slot: "dk1",
    label: "Text/Background - Dark 1",
    hex: "#000000",
    rgb: [0, 0, 0],
  },
  {
    slot: "lt1",
    label: "Text/Background - Light 1",
    hex: "#FFFFFF",
    rgb: [255, 255, 255],
  },
  {
    slot: "dk2",
    label: "Text/Background - Dark 2",
    hex: "#1E2B3C",
    rgb: [30, 43, 60],
  },
  {
    slot: "lt2",
    label: "Text/Background - Light 2",
    hex: "#EDEBE7",
    rgb: [237, 235, 231],
  },
  { slot: "accent1", label: "Accent 1", hex: "#2E6FD8", rgb: [46, 111, 216] },
  { slot: "accent2", label: "Accent 2", hex: "#F26B1D", rgb: [242, 107, 29] },
  { slot: "accent3", label: "Accent 3", hex: "#2EA36F", rgb: [46, 163, 111] },
  { slot: "accent4", label: "Accent 4", hex: "#8A5CD8", rgb: [138, 92, 216] },
  { slot: "accent5", label: "Accent 5", hex: "#D83F6B", rgb: [216, 63, 107] },
  { slot: "accent6", label: "Accent 6", hex: "#E3B21C", rgb: [227, 178, 28] },
  { slot: "hlink", label: "Hyperlink", hex: "#2E6FD8", rgb: [46, 111, 216] },
  {
    slot: "folHlink",
    label: "Followed Hyperlink",
    hex: "#7A5BA6",
    rgb: [122, 91, 166],
  },
] as const;

export const WORD_THEME_COLOR_BY_SLOT: ReadonlyMap<
  WordThemeColorSlot,
  WordThemeColorEntry
> = new Map(DEFAULT_WORD_THEME_COLORS.map((entry) => [entry.slot, entry]));

/** Standard Office theme color tint (>0) / shade (<0) steps. */
export const WORD_THEME_TINT_SHADE_STEPS: readonly number[] = [
  0.8, 0.6, 0.4, -0.25, -0.5,
] as const;

export type WordUnderlineStyle =
  | "none"
  | "single"
  | "words"
  | "double"
  | "thick"
  | "dotted"
  | "dash"
  | "dotDash"
  | "dotDotDash"
  | "wave"
  | "doubleWave";

export interface WordUnderlineEntry {
  readonly id: WordUnderlineStyle;
  readonly ooxml: string;
}

export const WORD_UNDERLINE_STYLES: readonly WordUnderlineEntry[] = [
  { id: "none", ooxml: "none" },
  { id: "single", ooxml: "single" },
  { id: "words", ooxml: "words" },
  { id: "double", ooxml: "double" },
  { id: "thick", ooxml: "thick" },
  { id: "dotted", ooxml: "dotted" },
  { id: "dash", ooxml: "dash" },
  { id: "dotDash", ooxml: "dotDash" },
  { id: "dotDotDash", ooxml: "dotDotDash" },
  { id: "wave", ooxml: "wave" },
  { id: "doubleWave", ooxml: "wavyDouble" },
] as const;

export const WORD_FONT_SIZE_PRESETS_PT: readonly number[] = [
  8, 9, 10, 10.5, 11, 12, 14, 16, 18, 20, 22, 24, 26, 28, 36, 48, 72,
] as const;

function clampByte(v: number): number {
  if (!Number.isFinite(v)) return 0;
  return Math.max(0, Math.min(255, Math.round(v)));
}

export function rgbToHex(rgb: WordRgbTuple): string {
  const r = clampByte(rgb[0]).toString(16).padStart(2, "0");
  const g = clampByte(rgb[1]).toString(16).padStart(2, "0");
  const b = clampByte(rgb[2]).toString(16).padStart(2, "0");
  return `#${r}${g}${b}`.toUpperCase();
}

export function parseRgbHex(raw: string): [number, number, number] | null {
  const trimmed = raw.trim();
  const hex = trimmed.startsWith("#") ? trimmed.slice(1) : trimmed;
  if (!/^[0-9a-fA-F]{6}$/.test(hex)) {
    return null;
  }
  return [
    Number.parseInt(hex.slice(0, 2), 16),
    Number.parseInt(hex.slice(2, 4), 16),
    Number.parseInt(hex.slice(4, 6), 16),
  ];
}

/**
 * Apply an OOXML tint (> 0, mixes toward white) or shade (< 0, mixes toward black).
 */
export function applyWordColorTintShade(
  rgb: WordRgbTuple,
  factor: number,
): [number, number, number] {
  const f = Math.max(-1, Math.min(1, Number.isFinite(factor) ? factor : 0));
  if (f >= 0) {
    return [
      clampByte(rgb[0] + (255 - rgb[0]) * f),
      clampByte(rgb[1] + (255 - rgb[1]) * f),
      clampByte(rgb[2] + (255 - rgb[2]) * f),
    ];
  }
  const scale = 1 + f;
  return [
    clampByte(rgb[0] * scale),
    clampByte(rgb[1] * scale),
    clampByte(rgb[2] * scale),
  ];
}

export function resolveWordTextColorCss(
  color: WordTextColor | undefined | null,
): string | null {
  if (!color || color === "Auto") return null;
  if (
    typeof color === "object" &&
    Array.isArray(color.Rgb) &&
    color.Rgb.length === 3
  ) {
    return rgbToHex(color.Rgb);
  }
  return null;
}

export function resolveWordHighlightCss(
  highlight: WordHighlightId | string | undefined | null,
): string | null {
  if (!highlight || highlight === "none") return null;
  const byId = WORD_HIGHLIGHT_BY_ID.get(highlight as WordHighlightId);
  if (byId) return byId.hex;
  const byOoxml = WORD_HIGHLIGHT_BY_OOXML.get(highlight);
  return byOoxml && byOoxml.id !== "none" ? byOoxml.hex : null;
}

export function nearestWordHighlightId(
  rgb: WordRgbTuple,
  maxDistanceSq = 4096,
): WordHighlightId | null {
  let best: WordHighlightId | null = null;
  let bestDist = maxDistanceSq;
  for (const entry of WORD_HIGHLIGHT_PALETTE) {
    if (entry.id === "none") continue;
    const dr = entry.rgb[0] - rgb[0];
    const dg = entry.rgb[1] - rgb[1];
    const db = entry.rgb[2] - rgb[2];
    const dist = dr * dr + dg * dg + db * db;
    if (dist <= bestDist) {
      bestDist = dist;
      best = entry.id;
    }
  }
  return best;
}
