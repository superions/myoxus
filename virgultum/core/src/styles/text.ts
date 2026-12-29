type StyleInfo = Record<string, string | number | null | undefined>;

import type { MyoxusLabelTone, MyoxusTextAttributes } from "../types";

const labelToneColors: Record<
  MyoxusLabelTone,
  Pick<StyleInfo, "background-color" | "color">
> = {
  neutral: {
    "background-color": "var(--myoxus-sem-surface-muted)",
    color: "var(--myoxus-sem-ink-soft)",
  },
  info: {
    "background-color": "var(--myoxus-sem-status-info-paper)",
    color: "var(--myoxus-sem-status-info-deep)",
  },
  positive: {
    "background-color": "var(--myoxus-sem-status-success-paper)",
    color: "var(--myoxus-sem-status-success-deep)",
  },
  warning: {
    "background-color": "var(--myoxus-sem-status-pending-paper)",
    color: "var(--myoxus-sem-status-pending-deep)",
  },
  danger: {
    "background-color": "var(--myoxus-sem-status-error-paper)",
    color: "var(--myoxus-sem-status-error-deep)",
  },
  accent: {
    "background-color": "var(--myoxus-sem-status-preset-paper)",
    color: "var(--myoxus-accent-primary)",
  },
};

export function isMyoxusLabelTone(value: unknown): value is MyoxusLabelTone {
  return typeof value === "string" && Object.hasOwn(labelToneColors, value);
}

/**
 * Resolves the persisted semantic tone into theme-owned label chrome. Invalid
 * future or imported values deliberately return no decoration so the literal
 * document text remains readable instead of acquiring an accidental meaning.
 */
export function myoxusLabelToneStyles(value: unknown): StyleInfo {
  if (!isMyoxusLabelTone(value)) return {};

  return {
    ...labelToneColors[value],
    display: "inline",
    "box-decoration-break": "clone",
    "-webkit-box-decoration-break": "clone",
    "border-radius": "var(--mantine-radius-sm)",
    "font-family": "var(--myoxus-typography-label-compact-family)",
    "font-size": "var(--myoxus-typography-label-compact-size)",
    "font-style": "var(--myoxus-typography-label-compact-font-style)",
    "font-weight": "var(--myoxus-typography-label-compact-weight)",
    "letter-spacing": "var(--myoxus-typography-label-compact-letter-spacing)",
    "line-height": "var(--myoxus-typography-label-compact-line-height)",
    "padding-block": "var(--mantine-spacing-2xs)",
    "padding-inline": "var(--mantine-spacing-xs)",
  };
}

function normalizeInlineFontFamily(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const trimmed = raw
    .trim()
    .replace(/^(['"])(.*)\1$/, "$2")
    .trim();
  if (!trimmed) return undefined;
  if (trimmed.startsWith("virgultum:surface:")) {
    const resolved = trimmed
      .slice("virgultum:surface:".length)
      .replace(/([a-z])([A-Z])/g, "$1 $2");
    return resolved ? JSON.stringify(resolved) : undefined;
  }
  if (trimmed.startsWith("myoxus:font:")) {
    const slot = trimmed.slice("myoxus:font:".length).toLowerCase();
    if (slot === "mono") return JSON.stringify("JetBrains Mono");
    if (slot === "serif") return JSON.stringify("Lora");
    return JSON.stringify("Inter");
  }
  return JSON.stringify(trimmed);
}

function parseLiteralRgb(
  value: string | null | undefined,
): [number, number, number] | null {
  if (!value) return null;
  const trimmed = value.trim();
  if (trimmed.startsWith("#")) {
    const hex = trimmed.slice(1);
    if (/^[0-9a-fA-F]{3}$/.test(hex)) {
      return [
        parseInt(hex[0] + hex[0], 16),
        parseInt(hex[1] + hex[1], 16),
        parseInt(hex[2] + hex[2], 16),
      ];
    }
    if (/^[0-9a-fA-F]{6}$/.test(hex)) {
      return [
        parseInt(hex.slice(0, 2), 16),
        parseInt(hex.slice(2, 4), 16),
        parseInt(hex.slice(4, 6), 16),
      ];
    }
    return null;
  }
  const rgbMatch =
    /^rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})(?:\s*,\s*([\d.]+))?\s*\)$/.exec(
      trimmed,
    );
  if (!rgbMatch) return null;
  if (rgbMatch[4] !== undefined && Number(rgbMatch[4]) < 0.5) return null;
  return [
    Math.min(255, Number(rgbMatch[1])),
    Math.min(255, Number(rgbMatch[2])),
    Math.min(255, Number(rgbMatch[3])),
  ];
}

/**
 * Computes readable foreground ink for literal hex/rgb background paints (such
 * as imported Word highlights or cell shadings) so text never turns invisible
 * on bright fills in Dark Mode or dark fills in Light Mode. Theme CSS tokens
 * return `undefined` so they continue inheriting mode-adaptive typography.
 */
export function adaptiveInkForBackground(
  value: string | null | undefined,
): string | undefined {
  const rgb = parseLiteralRgb(value);
  if (!rgb) return undefined;
  const linearize = (channel: number) => {
    const c = channel / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  const luminance =
    0.2126 * linearize(rgb[0]) +
    0.7152 * linearize(rgb[1]) +
    0.0722 * linearize(rgb[2]);
  return luminance > 0.179 ? "var(--myoxus-sem-text-marker-ink)" : "#ffffff";
}

export function myoxusTextStyles(
  props: MyoxusTextAttributes,
  override?: Readonly<StyleInfo>,
): StyleInfo {
  let textDecorations = "";
  if (props.underline) {
    textDecorations += "underline";
  }
  if (props.strike) {
    textDecorations += " line-through";
  }

  let inlineCodeStyle = {};
  if (props.code) {
    inlineCodeStyle = {
      "font-family": "var(--myoxus-typography-mono-family)",
      "font-size":
        "calc(var(--myoxus-typography-mono-size) * var(--myoxus-document-reading-scale, 1))",
      "font-weight": props.bold
        ? "bolder"
        : "var(--myoxus-typography-mono-weight)",
      "font-style": props.italic
        ? "italic"
        : "var(--myoxus-typography-mono-font-style)",
      "letter-spacing": "var(--myoxus-typography-mono-letter-spacing)",
      background: "var(--myoxus-background-code-block)",
      border: "1px solid var(--myoxus-border-color)",
      "border-radius": "4px",
      color: "var(--myoxus-text-primary-color)",
      "font-variant-ligatures": "none",
      "vertical-align": "bottom",
      "line-height": "var(--myoxus-typography-mono-line-height)",
    };
  }

  const inlineFontSize =
    typeof props.fontSize === "number" &&
    Number.isFinite(props.fontSize) &&
    props.fontSize >= 6 &&
    props.fontSize <= 200
      ? Math.round(props.fontSize)
      : undefined;
  const inlineFontFamily = normalizeInlineFontFamily(props.fontFamily);

  return {
    "font-weight": props.bold ? "bolder" : "inherit",
    "font-style": props.italic ? "italic" : "inherit",
    "font-size": inlineFontSize ? `${inlineFontSize}px` : undefined,
    "line-height": inlineFontSize ? "1.28" : undefined,
    "font-family": inlineFontFamily,
    "background-color": props.background ? props.background : undefined,
    // Neon fills stay bright in both modes, and imported literal hex/rgb fills
    // (e.g. Word highlights/shadings) require WCAG-safe adaptive ink in both
    // Light and Dark themes. Authored text colors still win, and semantic
    // CSS-variable fills continue inheriting mode-adaptive foreground ink.
    color:
      props.color ||
      (/^var\(--myoxus-sem-text-marker-(yellow|green|pink|orange|blue)\)$/.test(
        props.background ?? "",
      )
        ? "var(--myoxus-sem-text-marker-ink)"
        : adaptiveInkForBackground(props.background)),
    "text-decoration": textDecorations.length > 0 ? textDecorations : "none",
    ...inlineCodeStyle,
    ...myoxusLabelToneStyles(props.labelTone),
    ...override,
  };
}

export function documentFieldTextStyles(
  props: MyoxusTextAttributes,
): StyleInfo {
  return myoxusTextStyles(props, {
    "background-color": labelToneColors.info["background-color"],
  });
}
