// SPDX-License-Identifier: AGPL-3.0-or-later
import { mermaidMessages as m } from "../../i18n.js";
import type { MermaidSequenceModel } from "../../engine/sequence/index.js";
import type {
  MermaidVisualModel,
  MermaidVisualSubgraph,
} from "../runtime/gfx-model.js";
import { sequenceObjectFamilyData, sequenceFamilyPayload } from "./gfx-data.js";
import { sequenceSpanFrame, type SequenceLayout } from "./layout.js";
import {
  measureMermaidGfxText,
  resolveMermaidGfxProjectionTheme,
} from "../../mermaid-gfx-theme.js";
import { projectNeutralMermaidGfxSubgraphElement } from "../runtime/gfx-element-projection-defaults.js";
import { projectMermaidSourceStyle } from "../runtime/source-style-projection.js";
/** Transparent temporal glyphs need the foreground of their painted backdrop,
 * not the app surface. Reuse the source-fill contrast token so mode changes
 * neither persist a viewer's RGB nor alter authored colors. */
export function sequenceForegroundAt(
  model: MermaidVisualModel,
  x: number,
  y: number,
  fallback: string,
) {
  for (const group of [...(model.subgraphs ?? [])].reverse()) {
    const data = sequenceFamilyPayload(group);
    if (
      !["box", "rect"].includes(String(data?.role)) ||
      x < group.x ||
      x > group.x + group.width ||
      y < group.y ||
      y > group.y + group.height ||
      typeof data?.color !== "string" ||
      !data.color
    )
      continue;
    const foreground = projectMermaidSourceStyle({ fill: data.color }).color;
    if (foreground) return foreground;
  }
  return fallback;
}
export function sequenceBackgroundProjection(
  model: MermaidSequenceModel,
  layout: SequenceLayout,
): MermaidVisualSubgraph[] {
  const rightmostParticipant = layout.participants.size
    ? Math.max(...[...layout.participants.values()].map((p) => p.x + p.width))
    : null;
  let emptyBoxCursor =
    rightmostParticipant !== null
      ? rightmostParticipant + layout.config.actorMargin
      : layout.config.diagramMarginX;
  return model.backgrounds.map((background) => {
    const record = model.sourceDocument.records.find(
        (r) => r.sourceKey === background.id,
      )!,
      participants = background.participantIds.flatMap((id) =>
        layout.participants.has(id) ? [layout.participants.get(id)!] : [],
      ),
      displayLabel =
        background.label ||
        (background.kind === "box" ? m.sequenceBox() : m.sequenceRect()),
      headerHeight =
        Math.max(
          layout.config.labelBoxHeight,
          layout.typography.actor.lineHeight,
        ) +
        layout.config.boxTextMargin * 2;
    let frame;
    if (background.kind === "box") {
      if (participants.length) {
        const x =
            Math.min(...participants.map((p) => p.x)) - layout.config.boxMargin,
          width =
            Math.max(...participants.map((p) => p.x + p.width)) +
            layout.config.boxMargin -
            x;
        frame = {
          x,
          y: layout.config.diagramMarginY,
          width,
          height: layout.height - layout.config.diagramMarginY * 2,
        };
      } else {
        // Place empty boxes in a dedicated lane after all participants so they
        // never falsely wrap unrelated participants or clip fragment headers.
        const labelWidth =
            measureMermaidGfxText(displayLabel, layout.typography.actor).width +
            layout.config.boxTextMargin * 2,
          width =
            Math.max(layout.config.width, labelWidth) +
            layout.config.boxMargin * 2,
          x = emptyBoxCursor;
        emptyBoxCursor += width + layout.config.actorMargin;
        frame = {
          x,
          y: layout.config.diagramMarginY,
          width,
          height: layout.height - layout.config.diagramMarginY * 2,
        };
      }
    } else {
      frame = sequenceSpanFrame(layout, record, layout.config.boxMargin);
    }
    return {
      ...frame,
      id: background.id,
      title: background.label,
      displayLabel,
      nodeIds:
        background.kind === "box"
          ? model.participants
              .filter((p) => p.boxId === background.id)
              .map((p) => p.sourceKey)
          : [],
      parentId: record.parentId ?? undefined,
      familyData: sequenceObjectFamilyData({
        role: background.kind,
        sourceKey: background.id,
        color: background.color,
        label: background.label,
        headerHeight,
        typography: layout.typography.actor,
      }),
    };
  });
}
/** Background fill has no semantic hit area. The existing subgraph header is
 * its explicit selection target; messages and activation bars stay in front. */
export function sequenceBackgroundElementProjection(
  _model: unknown,
  group: MermaidVisualSubgraph,
) {
  const theme = resolveMermaidGfxProjectionTheme(),
    payload = group.familyData?.payload,
    color = payload?.color;
  return {
    ...projectNeutralMermaidGfxSubgraphElement(),
    filled: true,
    textDisplay: true,
    radius: 0,
    fillColor: theme.secondarySurfaceColor,
    color: theme.secondaryTextColor,
    strokeColor: theme.borderColor,
    strokeWidth: 1,
    ...(typeof color === "string" && color
      ? projectMermaidSourceStyle({ fill: color })
      : {}),
  };
}
