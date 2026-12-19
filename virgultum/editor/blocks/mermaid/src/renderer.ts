// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  parseTimelineSource,
  projectTimelineNativeRenderSource,
} from "./engine/timeline/parser.js";
import type { Mermaid } from "mermaid";
import { resolveMermaidGitGraphSource } from "./engine/gitgraph/parser.js";
import { formatGitGraphDiagnostic } from "./families/gitgraph/diagnostics.js";
import { gitGraphNativeRenderDefaults } from "./families/gitgraph/native-render-projection.js";
import { projectStateNativeRenderSource } from "./engine/state/source-document.js";
import { parseMermaidPacketSource } from "./engine/packet/parser.js";
import { detectMermaidDiagramType } from "./engine/diagram-types.js";
import { projectKanbanNativeRenderSource } from "./engine/kanban/config.js";
import { parseMermaidGanttSource } from "./engine/gantt/parser.js";
import { ganttDiagnosticText } from "./families/gantt/family.js";
import { timelineDiagnosticMessage } from "./families/timeline/family.js";
import { mermaidMessages } from "./i18n.js";
import { projectGanttNativeRenderSource } from "./engine/gantt/render-source.js";

export type MermaidRenderResult = {
  svg: string;
};

/** Source diagnostics are user-correctable, not transient renderer failures. */
export class MermaidRenderSourceError extends Error {}

export type MermaidRendererOptions = {
  fontFamily?: string;
  handDrawnSeed?: number;
  idPrefix?: string;
  look?: "classic" | "handDrawn";
  theme?: "default" | "dark" | "forest" | "neutral";
};

export const DEFAULT_MERMAID_FONT_FAMILY =
  "var(--myoxus-typography-body-family)";

/** Resolves the live UI color scheme ("dark" vs "default") from the closest
 * themed ancestor or document root so in-app SVG previews stay legible in Dark
 * mode while standalone exports retain their explicit theme. */
export function resolveMermaidPreviewTheme(
  scope?: Element | null,
): "default" | "dark" {
  let themed: Element | null = null;
  if (scope && typeof scope.closest === "function") {
    try {
      themed = scope.closest(
        "[data-theme='light'], [data-theme='dark'], [data-mantine-color-scheme='light'], [data-mantine-color-scheme='dark']",
      );
    } catch {
      themed = null;
    }
  }
  const fromScope =
    themed?.getAttribute("data-theme") ??
    themed?.getAttribute("data-mantine-color-scheme");
  if (fromScope === "dark") return "dark";
  if (fromScope === "light") return "default";
  const root = globalThis.document?.documentElement;
  const fromRoot =
    root?.getAttribute("data-theme") ??
    root?.getAttribute("data-mantine-color-scheme");
  return fromRoot === "dark" ? "dark" : "default";
}

/** Matches `@mermaid-js/diagram-gantt` `GANTT_METRICS.defaults` plus renderer flags. */
const MERMAID_GANTT_DEFAULTS = {
  titleTopMargin: 25,
  barHeight: 20,
  barGap: 4,
  topPadding: 50,
  rightPadding: 75,
  leftPadding: 75,
  gridLineStartPadding: 35,
  fontSize: 11,
  sectionFontSize: 11,
  numberSectionStyles: 4,
  axisFormat: "%Y-%m-%d",
  topAxis: false,
  weekday: "sunday",
  useMaxWidth: true,
} as const;

/** Matches `@mermaid-js/diagram-timeline` `TIMELINE_METRICS.common` defaults. */
const MERMAID_TIMELINE_DEFAULTS = {
  useMaxWidth: true,
  leftMargin: 150,
  padding: 50,
  disableMulticolor: false,
  fontSize: 16,
} as const;

let mermaidModule: Mermaid | null = null;
let handDrawnRegistered = false;
let handDrawnRegistration: Promise<void> | null = null;
let renderTail: Promise<void> = Promise.resolve();

function createRenderId(prefix = "myoxus-mermaid-diagram") {
  return `${prefix}-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

async function loadMermaid() {
  if (mermaidModule) return mermaidModule;
  const imported = await import("mermaid");
  mermaidModule = imported.default;
  return mermaidModule;
}

function sourceRequestsHandDrawn(source: string): boolean {
  return /\bhandDrawn\b/i.test(source);
}

/** Lazily registers Mermaid 13's optional hand-drawn extension only when used. */
async function ensureHandDrawnPlugin(mermaid: Mermaid): Promise<void> {
  if (handDrawnRegistered) return;
  handDrawnRegistration ??= (async () => {
    const { handDrawn } = await import("@mermaid-js/plugin-hand-drawn");
    await mermaid.registerPlugins([handDrawn]);
    handDrawnRegistered = true;
  })().catch((error) => {
    handDrawnRegistration = null;
    throw error;
  });
  await handDrawnRegistration;
}

/** The renderer initializes Mermaid without overriding this bound native ceiling. */
export async function readMermaidSourceLimit() {
  const { DEFAULT_LIMITS } = await import("@mermaid-js/core/limits");
  const limit = DEFAULT_LIMITS.maxSourceLength;
  if (typeof limit !== "number" || !Number.isFinite(limit) || limit < 1)
    throw new Error("source-limit");
  return limit;
}

/** Read native defaults, never the mutable config left by another diagram. */
export async function readMermaidGanttDefaults() {
  return { ...MERMAID_GANTT_DEFAULTS };
}

export async function readMermaidTimelineDefaults() {
  return { ...MERMAID_TIMELINE_DEFAULTS };
}

export async function renderMermaidSvg(
  source: string,
  options: MermaidRendererOptions = {},
): Promise<MermaidRenderResult> {
  // Mermaid shares initialized config across calls. Serialize initialization
  // plus rendering; a rejected render must not poison later renders.
  const result = renderTail.then(() => renderSerialized(source, options));
  renderTail = result.then(
    () => undefined,
    () => undefined,
  );
  return result;
}

/** Native grammar validation shares the render queue because Mermaid's
 * initialization mutates the same global runtime config. */
export function validateMermaidSource(source: string): Promise<void> {
  const result = renderTail.then(async () => {
    const mermaid = await loadMermaid();
    if (sourceRequestsHandDrawn(source)) {
      await ensureHandDrawnPlugin(mermaid);
    }
    mermaid.initialize({ startOnLoad: false, securityLevel: "strict" });
    const type = detectMermaidDiagramType(source);
    await mermaid.parse(
      type === "stateDiagram" || type === "stateDiagram-v2"
        ? projectStateNativeRenderSource(source)
        : source,
    );
  });
  renderTail = result.then(
    () => undefined,
    () => undefined,
  );
  return result;
}

async function renderSerialized(
  source: string,
  options: MermaidRendererOptions,
): Promise<MermaidRenderResult> {
  if (detectMermaidDiagramType(source) === "gitGraph") {
    const errors = resolveMermaidGitGraphSource(source).diagnostics.filter(
      (d) => d.severity === "error",
    );
    // Native GitGraph traverses the final ID map recursively. A cyclic map can
    // overflow or leave partial SVG; expose its owning Source diagnosis first.
    if (errors.length)
      throw new MermaidRenderSourceError(
        errors.map((d) => formatGitGraphDiagnostic(d, source)).join("\n"),
      );
  }
  const packetModel =
    detectMermaidDiagramType(source) === "packet"
      ? parseMermaidPacketSource(source)
      : null;
  const packetDisplayDiagnostic = packetModel?.diagnostics.find(
    (issue) => issue.code !== "syntax",
  );
  // Native populate stops allocating at its row guard without throwing, then returns
  // a partial diagram. Reject that projection before it can look like a complete Packet.
  if (packetDisplayDiagnostic)
    throw new MermaidRenderSourceError(
      `Packet line ${packetDisplayDiagnostic.line}: ${packetDisplayDiagnostic.message}`,
    );
  const ganttModel =
    detectMermaidDiagramType(source) === "gantt"
      ? parseMermaidGanttSource(source)
      : null;
  if (ganttModel?.ambiguous)
    throw new MermaidRenderSourceError(
      ganttModel.diagnostics.map(ganttDiagnosticText).join("\n") ||
        mermaidMessages.ganttAmbiguousSource(),
    );
  if (ganttModel?.tasks.some((task) => !ganttModel.intervals[task.recordId]))
    throw new MermaidRenderSourceError(
      ganttModel.diagnostics.map(ganttDiagnosticText).join("\n") ||
        mermaidMessages.ganttDiagnosticInvalidSchedule(),
    );
  // Native Gantt derives its time scale from tasks. An empty domain makes its
  // today line emit NaN coordinates; preserve the host's existing empty state.
  if (ganttModel && !ganttModel.tasks.length && !ganttModel.diagnostics.length)
    return { svg: "" };
  const timelineModel =
    detectMermaidDiagramType(source) === "timeline"
      ? parseTimelineSource(source)
      : null;
  if (timelineModel?.diagnostics.length)
    throw new MermaidRenderSourceError(
      timelineModel.diagnostics.map(timelineDiagnosticMessage).join("\n"),
    );
  if (
    timelineModel &&
    !timelineModel.periods.length &&
    !timelineModel.sections.length
  )
    return { svg: "" };
  const normalized = timelineModel
    ? projectTimelineNativeRenderSource(timelineModel).trim()
    : detectMermaidDiagramType(source) === "kanban"
      ? projectKanbanNativeRenderSource(source.trim())
      : ["stateDiagram", "stateDiagram-v2"].includes(
            detectMermaidDiagramType(source),
          )
        ? projectStateNativeRenderSource(source.trim())
        : projectGanttNativeRenderSource(source.trim());
  if (!normalized) {
    return { svg: "" };
  }

  const mermaid = await loadMermaid();
  if (options.look === "handDrawn" || sourceRequestsHandDrawn(normalized)) {
    await ensureHandDrawnPlugin(mermaid);
  }
  const nativeDefaults =
    detectMermaidDiagramType(source) === "gitGraph"
      ? gitGraphNativeRenderDefaults(source)
      : undefined;
  mermaid.initialize({
    startOnLoad: false,
    ...nativeDefaults,
    theme: options.theme ?? nativeDefaults?.theme ?? "default",
    securityLevel: "strict",
    fontFamily:
      options.fontFamily ??
      nativeDefaults?.fontFamily ??
      DEFAULT_MERMAID_FONT_FAMILY,
    ...(options.look ? { look: options.look } : {}),
    ...(options.handDrawnSeed !== undefined
      ? { handDrawnSeed: options.handDrawnSeed }
      : {}),
    flowchart: {
      useMaxWidth: true,
    },
    sequence: {
      useMaxWidth: true,
    },
    gantt: {
      useMaxWidth: true,
    },
    gitGraph: {
      useMaxWidth: true,
    },
    journey: {
      useMaxWidth: true,
    },
    pie: {
      useMaxWidth: true,
    },
  });

  const renderId = createRenderId(options.idPrefix);
  const { svg } = await mermaid.render(renderId, normalized);
  return { svg };
}
