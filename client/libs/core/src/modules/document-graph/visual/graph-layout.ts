// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

export type GraphLayoutNode = {
  id: string;
  kind: "document" | "database";
};

export type GraphLayoutEdge = {
  source: string;
  target: string;
};

export type GraphPosition = { x: number; y: number };

export type GraphBounds = {
  x: number;
  y: number;
  width: number;
  height: number;
};

export type GraphFramingTarget = {
  mode: "full" | "primary-cluster";
  nodeIds: string[];
  bounds: GraphBounds;
  estimatedFullZoom: number;
  estimatedTargetZoom: number;
};

export type GraphDotLabelCandidate = {
  id: string;
  position: GraphPosition;
  label: string;
  priority: number;
  eligibleAtAnyZoom: boolean;
  alwaysKeep?: boolean;
};

export const GRAPH_MIN_ZOOM = 0.15;
export const GRAPH_PRIMARY_CLUSTER_MIN_ZOOM = 0.45;
export const GRAPH_PRIMARY_CLUSTER_MIN_SHARE = 0.5;
export const GRAPH_OVERVIEW_LABEL_LOD_ZOOM = 0.55;

/**
 * Shared screen-space scale factor for dot label capsules across zoom levels:
 * - below the LOD threshold on full graphs, gently boosts up to 1.35x so
 *   overview landmark pills remain readable without ballooning;
 * - above 1x zoom on both compact and full graphs, attenuates sub-linearly
 *   (`1 / sqrt(zoom)`, floored at 0.65x) so zooming in increases relative
 *   clearance between adjacent capsules and progressively reveals more labels.
 */
export function computeGraphOverviewLabelScale(
  zoom: number,
  compact = false,
): number {
  if (zoom > 1) {
    const attenuated = Math.max(0.65, 1 / Math.sqrt(zoom));
    return Math.round(attenuated * 20) / 20;
  }
  if (compact || zoom >= GRAPH_OVERVIEW_LABEL_LOD_ZOOM) return 1;
  const compensated = Math.min(1.35, 0.72 / Math.max(0.35, zoom));
  return Math.round(compensated * 20) / 20;
}

/**
 * Deterministic zoom-adaptive greedy spatial culling for dot-mode label
 * capsules. Higher-priority anchors (hovered, focused, selected, landmarks,
 * active neighbors) claim screen-space capsule rectangles first so dense Local
 * and Global graphs never collapse into overlapping white label pills.
 */
export function selectVisibleDotLabelIds(
  candidates: readonly GraphDotLabelCandidate[],
  options: {
    zoom: number;
    compact?: boolean;
    lodZoomThreshold?: number;
  },
): Set<string> {
  const zoom = Math.max(GRAPH_MIN_ZOOM, options.zoom);
  const compact = Boolean(options.compact);
  const lodZoomThreshold =
    options.lodZoomThreshold ?? GRAPH_OVERVIEW_LABEL_LOD_ZOOM;
  const showNonAnchorLabels = zoom >= lodZoomThreshold;
  const scale = computeGraphOverviewLabelScale(zoom, compact);
  // Label capsules render inside ReactFlow's `.react-flow__viewport` (which
  // applies `scale(zoom)`) and apply their own CSS `scale(labelScale)`, so
  // true rendered screen-space dimensions scale by `scale * zoom`.
  const effectiveScale = scale * zoom;
  // World-space capsule geometry matches DOT_LABEL_CAPSULE_STYLE (rem * 16px):
  // 8.5rem (136px) in compact Local Graph, 11.5rem (184px) in full Global Graph.
  const maxCapsuleWidth = (compact ? 136 : 184) * effectiveScale;
  const capsuleHeight = 22 * effectiveScale;
  const padX = 6;
  const padY = 4;
  // Dot hit target is 28x28 world units; capsule hangs 6 world units below it.
  const dotCenterOffsetX = 14;
  const labelTopOffsetY = 34;

  const ordered = candidates
    .filter(
      (candidate) =>
        candidate.alwaysKeep ||
        candidate.eligibleAtAnyZoom ||
        showNonAnchorLabels,
    )
    .sort(
      (left, right) =>
        (right.alwaysKeep ? 1 : 0) - (left.alwaysKeep ? 1 : 0) ||
        right.priority - left.priority ||
        left.id.localeCompare(right.id),
    );

  const visible = new Set<string>();
  const acceptedRects: Array<{
    left: number;
    right: number;
    top: number;
    bottom: number;
  }> = [];

  for (const candidate of ordered) {
    const estimatedWidth = Math.min(
      maxCapsuleWidth,
      Math.max(44, candidate.label.trim().length * 6.8 + 18) * effectiveScale,
    );
    const centerX = (candidate.position.x + dotCenterOffsetX) * zoom;
    const top = (candidate.position.y + labelTopOffsetY) * zoom;
    const rect = {
      left: centerX - estimatedWidth / 2 - padX,
      right: centerX + estimatedWidth / 2 + padX,
      top: top - padY,
      bottom: top + capsuleHeight + padY,
    };

    if (!candidate.alwaysKeep) {
      const collides = acceptedRects.some(
        (existing) =>
          !(
            rect.right <= existing.left ||
            rect.left >= existing.right ||
            rect.bottom <= existing.top ||
            rect.top >= existing.bottom
          ),
      );
      if (collides) {
        continue;
      }
    }

    visible.add(candidate.id);
    acceptedRects.push(rect);
  }

  return visible;
}

const GOLDEN_ANGLE = Math.PI * (3 - Math.sqrt(5));
const DEG_TO_RAD = Math.PI / 180;
const FOCUS_MAX_NODES_PER_RING = 12;
const FOCUS_INCOMING_ARC_DEG: readonly [number, number] = [115, 245];
const FOCUS_OUTGOING_ARC_DEG: readonly [number, number] = [-65, 65];
const FOCUS_OUTER_INCOMING_ARC_DEG: readonly [number, number] = [105, 255];
const FOCUS_OUTER_OUTGOING_ARC_DEG: readonly [number, number] = [-75, 75];

/**
 * Deterministic graph layout supporting both compact focused ego graphs
 * (concentric radial arcs around the focus document) and larger workspace
 * graphs (connected-component-aware Fruchterman-Reingold force simulation with
 * compact satellite packing and outer orphan rings).
 */
export function layoutDocumentGraph(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  preferredCenterId?: string,
  options?: {
    mode?: "focus" | "force";
    compactNodes?: boolean;
    compactSurface?: boolean;
  },
): Map<string, GraphPosition> {
  const positions = new Map<string, GraphPosition>();
  if (nodes.length === 0) return positions;
  if (nodes.length === 1) {
    positions.set(nodes[0]!.id, { x: 0, y: 0 });
    return positions;
  }

  const degree = computeNodeDegrees(nodes, edges);

  const center =
    nodes.find((node) => node.id === preferredCenterId) ??
    [...nodes].sort(
      (left, right) =>
        (degree.get(right.id) ?? 0) - (degree.get(left.id) ?? 0) ||
        left.id.localeCompare(right.id),
    )[0]!;

  const useFocusLayout =
    options?.mode === "focus" ||
    (options?.mode !== "force" && nodes.length <= 7);

  if (useFocusLayout) {
    return layoutFocusedRings(
      nodes,
      edges,
      center,
      Boolean(options?.compactNodes),
      Boolean(options?.compactSurface),
    );
  }

  return layoutForceDirected(
    nodes,
    edges,
    degree,
    center.id,
    Boolean(options?.compactNodes),
  );
}

/**
 * Partition connected nodes (degree > 0) into deterministic undirected
 * connected components sorted by descending size, optional preferred-center
 * membership, and ascending smallest node ID.
 */
export function findConnectedComponents(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  preferredCenterId?: string,
): string[][] {
  const nodeIds = new Set(nodes.map((node) => node.id));
  const adjacency = new Map<string, Set<string>>();
  for (const edge of edges) {
    if (
      edge.source === edge.target ||
      !nodeIds.has(edge.source) ||
      !nodeIds.has(edge.target)
    ) {
      continue;
    }
    let sourceSet = adjacency.get(edge.source);
    if (!sourceSet) {
      sourceSet = new Set();
      adjacency.set(edge.source, sourceSet);
    }
    let targetSet = adjacency.get(edge.target);
    if (!targetSet) {
      targetSet = new Set();
      adjacency.set(edge.target, targetSet);
    }
    sourceSet.add(edge.target);
    targetSet.add(edge.source);
  }

  const visited = new Set<string>();
  const components: string[][] = [];
  const sortedConnectedIds = [...adjacency.keys()].sort((a, b) =>
    a.localeCompare(b),
  );

  for (const startId of sortedConnectedIds) {
    if (visited.has(startId)) continue;
    const queue = [startId];
    visited.add(startId);
    const component: string[] = [];
    let head = 0;
    while (head < queue.length) {
      const current = queue[head]!;
      head += 1;
      component.push(current);
      const neighbors = [...(adjacency.get(current) ?? [])].sort((a, b) =>
        a.localeCompare(b),
      );
      for (const next of neighbors) {
        if (!visited.has(next)) {
          visited.add(next);
          queue.push(next);
        }
      }
    }
    component.sort((a, b) => a.localeCompare(b));
    components.push(component);
  }

  components.sort((left, right) => {
    if (right.length !== left.length) return right.length - left.length;
    if (preferredCenterId) {
      const leftHasCenter = left.includes(preferredCenterId) ? 0 : 1;
      const rightHasCenter = right.includes(preferredCenterId) ? 0 : 1;
      if (leftHasCenter !== rightHasCenter) {
        return leftHasCenter - rightHasCenter;
      }
    }
    return (left[0] ?? "").localeCompare(right[0] ?? "");
  });

  return components;
}

/**
 * Deterministic initial-camera framing helper for workspace overview graphs.
 * Whenever the primary connected component holds >= 50% of connected nodes and
 * fitting the full graph would drop below zoom 0.45, frames the primary
 * component at >= 0.45 (clamped to [minZoom, maxZoom]).
 */
export function computeGraphFramingTarget(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  positions: ReadonlyMap<string, GraphPosition>,
  viewport: { width: number; height: number },
  options?: {
    compactNodes?: boolean;
    padding?: number;
    maxZoom?: number;
    minZoom?: number;
    preferredCenterId?: string;
  },
): GraphFramingTarget {
  const padding = options?.padding ?? 0.12;
  const minZoom = options?.minZoom ?? GRAPH_MIN_ZOOM;
  const maxZoom = options?.maxZoom ?? 1.05;
  const nodeSize = options?.compactNodes
    ? { width: 32, height: 32 }
    : { width: 184, height: 104 };

  const positionedIds = nodes
    .map((node) => node.id)
    .filter((id) => positions.has(id));
  const fullBounds = computeNodeBounds(positionedIds, positions, nodeSize);

  if (
    positionedIds.length === 0 ||
    viewport.width <= 0 ||
    viewport.height <= 0
  ) {
    return {
      mode: "full",
      nodeIds: positionedIds,
      bounds: fullBounds,
      estimatedFullZoom: 1,
      estimatedTargetZoom: 1,
    };
  }

  const rawFullZoom = computeRawFitZoom(fullBounds, viewport, padding);
  const estimatedFullZoom = clampZoom(rawFullZoom, minZoom, maxZoom);

  const components = findConnectedComponents(
    nodes,
    edges,
    options?.preferredCenterId,
  );
  const totalConnected = components.reduce(
    (sum, component) => sum + component.length,
    0,
  );
  const primary = components[0] ?? [];

  if (
    totalConnected > 0 &&
    primary.length / totalConnected >= GRAPH_PRIMARY_CLUSTER_MIN_SHARE &&
    estimatedFullZoom < GRAPH_PRIMARY_CLUSTER_MIN_ZOOM
  ) {
    const primaryIds = primary.filter((id) => positions.has(id));
    if (primaryIds.length > 0) {
      const primaryBounds = computeNodeBounds(primaryIds, positions, nodeSize);
      const rawPrimaryZoom = computeRawFitZoom(
        primaryBounds,
        viewport,
        padding,
      );
      // Frame the primary cluster only when it genuinely fits above the minimum
      // readable zoom and meaningfully improves over full-graph fit; never
      // inflate zoom past rawPrimaryZoom and crop large connected clusters.
      if (
        rawPrimaryZoom >= GRAPH_PRIMARY_CLUSTER_MIN_ZOOM &&
        rawPrimaryZoom > rawFullZoom * 1.15
      ) {
        const estimatedTargetZoom = clampZoom(rawPrimaryZoom, minZoom, maxZoom);
        return {
          mode: "primary-cluster",
          nodeIds: primaryIds,
          bounds: primaryBounds,
          estimatedFullZoom,
          estimatedTargetZoom,
        };
      }
    }
  }

  return {
    mode: "full",
    nodeIds: positionedIds,
    bounds: fullBounds,
    estimatedFullZoom,
    estimatedTargetZoom: estimatedFullZoom,
  };
}

function layoutFocusedRings(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  center: GraphLayoutNode,
  compactNodes: boolean,
  compactSurface = false,
): Map<string, GraphPosition> {
  const positions = new Map<string, GraphPosition>();
  positions.set(center.id, { x: 0, y: 0 });

  const remaining = nodes.filter((node) => node.id !== center.id);
  const incomingIds = new Set(
    edges
      .filter((edge) => edge.target === center.id)
      .map((edge) => edge.source),
  );
  const outgoingIds = new Set(
    edges
      .filter((edge) => edge.source === center.id)
      .map((edge) => edge.target),
  );

  // Bidirectional 1-hop neighbors preserve incoming precedence on the left arc.
  const directIncoming = remaining
    .filter((node) => incomingIds.has(node.id))
    .sort((a, b) => a.id.localeCompare(b.id));
  const directOutgoing = remaining
    .filter((node) => !incomingIds.has(node.id) && outgoingIds.has(node.id))
    .sort((a, b) => a.id.localeCompare(b.id));
  const directIncomingSet = new Set(directIncoming.map((node) => node.id));
  const directOutgoingSet = new Set(directOutgoing.map((node) => node.id));
  const directIds = new Set([...directIncomingSet, ...directOutgoingSet]);
  const outer = remaining
    .filter((node) => !directIds.has(node.id))
    .sort((a, b) => a.id.localeCompare(b.id));

  const ring1Radius = compactNodes ? (compactSurface ? 120 : 180) : 280;
  const ring2Radius = compactNodes ? (compactSurface ? 195 : 280) : 500;
  const resolveRingCapacity = (
    radius: number,
    arcDeg: readonly [number, number],
    interleave: boolean,
  ) => {
    if (compactNodes) {
      if (!compactSurface) return FOCUS_MAX_NODES_PER_RING;
      // Keep 28px dot hit targets clear on tight right-rail rings while fitting
      // up to 24 skewed neighbors on 2 rings at >= 0.72 default zoom.
      const arcRad = Math.abs(arcDeg[1] - arcDeg[0]) * DEG_TO_RAD;
      return Math.max(8, Math.floor((radius * arcRad) / 28));
    }
    return computeNonOverlappingCardArcCapacity(radius, arcDeg, interleave);
  };

  const maxIncomingRadius = placeConcentricArcs(
    positions,
    directIncoming,
    FOCUS_INCOMING_ARC_DEG,
    ring1Radius,
    ring2Radius,
    resolveRingCapacity,
  );
  const maxOutgoingRadius = placeConcentricArcs(
    positions,
    directOutgoing,
    FOCUS_OUTGOING_ARC_DEG,
    ring1Radius,
    ring2Radius,
    resolveRingCapacity,
  );

  if (outer.length > 0) {
    placeOuterFocusHops(
      positions,
      outer,
      edges,
      center.id,
      directIncomingSet,
      directOutgoingSet,
      Math.max(ring1Radius, maxIncomingRadius, maxOutgoingRadius),
      compactNodes,
      compactSurface,
    );
  }

  return positions;
}

/**
 * Computes the largest number of 184x104 cards that can sit along a symmetric
 * focus arc at `radius` without pairwise bounding-box overlap (including a
 * 12 px breathing margin).
 */
function computeNonOverlappingCardArcCapacity(
  radius: number,
  arcDeg: readonly [number, number],
  interleave: boolean,
): number {
  const minW = 196;
  const minH = 116;
  const [startDeg, endDeg] = arcDeg;
  const span = endDeg - startDeg;
  const midDeg = (startDeg + endDeg) / 2;

  let best = 1;
  for (let count = 2; count <= 24; count += 1) {
    const effectiveSpan = span * Math.min(1, count / 5);
    const arcStart = midDeg - effectiveSpan / 2;
    let collides = false;
    for (let i = 0; i < count - 1; i += 1) {
      const a1 =
        (interleave
          ? arcStart + ((i + 0.5) / count) * effectiveSpan
          : arcStart + (i / (count - 1)) * effectiveSpan) * DEG_TO_RAD;
      const a2 =
        (interleave
          ? arcStart + ((i + 1.5) / count) * effectiveSpan
          : arcStart + ((i + 1) / (count - 1)) * effectiveSpan) * DEG_TO_RAD;
      const dx = Math.abs(Math.cos(a2) - Math.cos(a1)) * radius;
      const dy = Math.abs(Math.sin(a2) - Math.sin(a1)) * radius;
      if (dx < minW && dy < minH) {
        collides = true;
        break;
      }
    }
    if (collides) break;
    best = count;
  }
  return best;
}

function placeConcentricArcs(
  positions: Map<string, GraphPosition>,
  sideNodes: GraphLayoutNode[],
  arcDeg: readonly [number, number],
  ring1Radius: number,
  ring2Radius: number,
  resolveRingCapacity: (
    radius: number,
    arcDeg: readonly [number, number],
    interleave: boolean,
  ) => number,
): number {
  if (sideNodes.length === 0) return 0;

  const ringStep = ring2Radius - ring1Radius;
  const capacities: number[] = [];
  let totalCapacity = 0;
  let ringIndex = 0;
  while (totalCapacity < sideNodes.length) {
    const radius =
      ringIndex === 0
        ? ring1Radius
        : ringIndex === 1
          ? ring2Radius
          : ring2Radius + (ringIndex - 1) * ringStep;
    const cap = Math.max(
      1,
      resolveRingCapacity(radius, arcDeg, ringIndex % 2 === 1),
    );
    capacities.push(cap);
    totalCapacity += cap;
    ringIndex += 1;
  }

  // Distribute nodes across the chosen rings proportionally without ever
  // exceeding any ring's geometric capacity.
  const counts = capacities.map(() => 0);
  let remaining = sideNodes.length;
  let cursor = 0;
  while (remaining > 0) {
    if (counts[cursor]! < capacities[cursor]!) {
      counts[cursor] = counts[cursor]! + 1;
      remaining -= 1;
    }
    cursor = (cursor + 1) % counts.length;
  }

  let offset = 0;
  let maxUsedRadius = ring1Radius;

  for (let i = 0; i < counts.length; i += 1) {
    const count = counts[i]!;
    if (count === 0) continue;
    const slice = sideNodes.slice(offset, offset + count);
    offset += count;

    const radius =
      i === 0
        ? ring1Radius
        : i === 1
          ? ring2Radius
          : ring2Radius + (i - 1) * ringStep;
    maxUsedRadius = Math.max(maxUsedRadius, radius);

    placeNodesOnArc(positions, slice, arcDeg, radius, i % 2 === 1);
  }

  return maxUsedRadius;
}

function placeNodesOnArc(
  positions: Map<string, GraphPosition>,
  ringNodes: GraphLayoutNode[],
  arcDeg: readonly [number, number],
  radius: number,
  interleave: boolean,
) {
  const count = ringNodes.length;
  if (count === 0) return;

  const [startDeg, endDeg] = arcDeg;
  const midDeg = (startDeg + endDeg) / 2;

  if (count === 1) {
    const rad = midDeg * DEG_TO_RAD;
    positions.set(ringNodes[0]!.id, {
      x: Math.round(Math.cos(rad) * radius),
      y: Math.round(Math.sin(rad) * radius),
    });
    return;
  }

  // Keep 2-4 neighbor arcs compact while expanding to the full arc for 5+ nodes.
  const fullSpan = endDeg - startDeg;
  const effectiveSpan = fullSpan * Math.min(1, count / 5);
  const arcStart = midDeg - effectiveSpan / 2;

  ringNodes.forEach((node, index) => {
    const angleDeg = interleave
      ? arcStart + ((index + 0.5) / count) * effectiveSpan
      : arcStart + (index / (count - 1)) * effectiveSpan;
    const rad = angleDeg * DEG_TO_RAD;
    positions.set(node.id, {
      x: Math.round(Math.cos(rad) * radius),
      y: Math.round(Math.sin(rad) * radius),
    });
  });
}

function placeOuterFocusHops(
  positions: Map<string, GraphPosition>,
  outerNodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  centerId: string,
  directIncomingSet: ReadonlySet<string>,
  directOutgoingSet: ReadonlySet<string>,
  maxDirectRadius: number,
  compactNodes: boolean,
  compactSurface = false,
) {
  const adjacency = new Map<string, Set<string>>();
  for (const edge of edges) {
    if (edge.source === edge.target) continue;
    let sSet = adjacency.get(edge.source);
    if (!sSet) {
      sSet = new Set();
      adjacency.set(edge.source, sSet);
    }
    let tSet = adjacency.get(edge.target);
    if (!tSet) {
      tSet = new Set();
      adjacency.set(edge.target, tSet);
    }
    sSet.add(edge.target);
    tSet.add(edge.source);
  }

  const hopDistance = new Map<string, number>([[centerId, 0]]);
  const sideBias = new Map<string, "left" | "right" | "neutral">();
  const queue = [centerId];

  let head = 0;
  while (head < queue.length) {
    const current = queue[head]!;
    head += 1;
    const currentHop = hopDistance.get(current) ?? 0;
    const neighbors = [...(adjacency.get(current) ?? [])].sort((a, b) =>
      a.localeCompare(b),
    );
    for (const next of neighbors) {
      if (!hopDistance.has(next)) {
        hopDistance.set(next, currentHop + 1);
        if (current === centerId) {
          sideBias.set(
            next,
            directIncomingSet.has(next)
              ? "left"
              : directOutgoingSet.has(next)
                ? "right"
                : "neutral",
          );
        } else {
          sideBias.set(next, sideBias.get(current) ?? "neutral");
        }
        queue.push(next);
      }
    }
  }

  const buckets = new Map<number, GraphLayoutNode[]>();
  const fallbackHop =
    Math.max(2, ...[...hopDistance.values()].filter(Number.isFinite)) + 1;
  for (const node of outerNodes) {
    const hop = hopDistance.get(node.id) ?? fallbackHop;
    const list = buckets.get(hop) ?? [];
    list.push(node);
    buckets.set(hop, list);
  }

  const sortedHops = [...buckets.keys()].sort((a, b) => a - b);
  const hopStep = compactNodes ? (compactSurface ? 75 : 115) : 220;
  const minArcSpacing = compactNodes ? (compactSurface ? 36 : 76) : 210;
  let currentRadius = maxDirectRadius + hopStep;

  for (const hop of sortedHops) {
    const hopNodes = (buckets.get(hop) ?? []).sort((a, b) =>
      a.id.localeCompare(b.id),
    );
    const leftNodes = hopNodes.filter(
      (node) => sideBias.get(node.id) === "left",
    );
    const rightNodes = hopNodes.filter(
      (node) => sideBias.get(node.id) === "right",
    );
    const neutralNodes = hopNodes.filter(
      (node) =>
        sideBias.get(node.id) !== "left" && sideBias.get(node.id) !== "right",
    );

    let maxHopRadius = currentRadius;
    const resolveOuterCapacity = (
      radius: number,
      arcDeg: readonly [number, number],
      interleave: boolean,
    ) => {
      if (!compactNodes) {
        return computeNonOverlappingCardArcCapacity(radius, arcDeg, interleave);
      }
      const arcRad = Math.abs(arcDeg[1] - arcDeg[0]) * DEG_TO_RAD;
      return Math.max(6, Math.floor((radius * arcRad) / minArcSpacing));
    };

    if (leftNodes.length > 0) {
      maxHopRadius = Math.max(
        maxHopRadius,
        placeConcentricArcs(
          positions,
          leftNodes,
          FOCUS_OUTER_INCOMING_ARC_DEG,
          currentRadius,
          currentRadius + hopStep,
          resolveOuterCapacity,
        ),
      );
    }
    if (rightNodes.length > 0) {
      maxHopRadius = Math.max(
        maxHopRadius,
        placeConcentricArcs(
          positions,
          rightNodes,
          FOCUS_OUTER_OUTGOING_ARC_DEG,
          currentRadius,
          currentRadius + hopStep,
          resolveOuterCapacity,
        ),
      );
    }
    if (neutralNodes.length > 0) {
      const neutralRadius =
        leftNodes.length > 0 || rightNodes.length > 0
          ? maxHopRadius + hopStep
          : currentRadius;
      maxHopRadius = Math.max(
        maxHopRadius,
        placeFullCircleRings(
          positions,
          neutralNodes,
          neutralRadius,
          hopStep,
          minArcSpacing,
        ),
      );
    }

    currentRadius = maxHopRadius + hopStep;
  }
}

function placeFullCircleRings(
  positions: Map<string, GraphPosition>,
  nodes: GraphLayoutNode[],
  startRadius: number,
  ringStep: number,
  arcSpacing: number,
): number {
  let placed = 0;
  let ring = 0;
  let maxRadius = startRadius;
  while (placed < nodes.length) {
    const r = startRadius + ring * ringStep;
    maxRadius = r;
    const capacity = Math.max(8, Math.floor((2 * Math.PI * r) / arcSpacing));
    const countInRing = Math.min(capacity, nodes.length - placed);
    const angleOffset = (ring % 2) * (Math.PI / Math.max(1, countInRing));
    for (let i = 0; i < countInRing; i += 1) {
      const node = nodes[placed + i]!;
      const angle =
        (i / Math.max(1, countInRing)) * Math.PI * 2 -
        Math.PI / 2 +
        angleOffset;
      positions.set(node.id, {
        x: Math.round(Math.cos(angle) * r),
        y: Math.round(Math.sin(angle) * r),
      });
    }
    placed += countInRing;
    ring += 1;
  }
  return maxRadius;
}

function layoutForceDirected(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  degree: Map<string, number>,
  centerId: string,
  compactNodes: boolean,
): Map<string, GraphPosition> {
  const positions = new Map<string, GraphPosition>();
  const connectedComponents = findConnectedComponents(nodes, edges, centerId);
  const connectedIdSet = new Set(connectedComponents.flat());
  const orphans = nodes
    .filter((node) => !connectedIdSet.has(node.id))
    .sort((a, b) => a.id.localeCompare(b.id));

  // When the entire workspace consists of unlinked documents, pack all nodes
  // into a tight centered grid instead of a giant hollow donut ring.
  if (connectedComponents.length === 0 && orphans.length > 0) {
    const cols = Math.max(3, Math.ceil(Math.sqrt(orphans.length * 1.45)));
    const rows = Math.ceil(orphans.length / cols);
    const stepX = compactNodes ? 110 : 240;
    const stepY = compactNodes ? 56 : 115;
    orphans.forEach((node, idx) => {
      const col = idx % cols;
      const row = Math.floor(idx / cols);
      positions.set(node.id, {
        x: Math.round((col - (cols - 1) / 2) * stepX),
        y: Math.round((row - (rows - 1) / 2) * stepY),
      });
    });
    return positions;
  }

  const componentLayouts = connectedComponents.map((componentIds) =>
    layoutConnectedComponent(
      componentIds,
      edges,
      degree,
      centerId,
      compactNodes,
    ),
  );

  const primary = componentLayouts[0]!;
  for (const [id, pos] of primary.positions) {
    positions.set(id, {
      x: Math.round(pos.x),
      y: Math.round(pos.y),
    });
  }

  // Pack satellite components tightly around the primary component's bounding
  // radius so small disconnected islands never double the bounding box.
  const satellites = componentLayouts.slice(1);
  if (satellites.length > 0) {
    const satelliteGap = compactNodes ? 68 : 130;
    let ringInnerRadius = primary.packRadius + satelliteGap;
    let ringCenterRadius = ringInnerRadius + satellites[0]!.packRadius;
    let ringOuterRadius = ringCenterRadius + satellites[0]!.packRadius;
    let usedAngle = 0;
    let ringAnchorOffset = 0;

    for (const satellite of satellites) {
      const effectiveCenterRadius = Math.max(
        ringCenterRadius,
        ringInnerRadius + satellite.packRadius,
      );
      const halfSpan = Math.asin(
        Math.min(
          0.95,
          (satellite.packRadius + satelliteGap * 0.45) /
            Math.max(effectiveCenterRadius, satellite.packRadius + 1),
        ),
      );
      const wedge = Math.max(halfSpan * 2, 0.08);

      if (usedAngle > 0 && usedAngle + wedge > Math.PI * 2) {
        ringInnerRadius = ringOuterRadius + satelliteGap;
        ringCenterRadius = ringInnerRadius + satellite.packRadius;
        ringOuterRadius = ringCenterRadius + satellite.packRadius;
        usedAngle = 0;
        ringAnchorOffset = 0;
      }

      const placementRadius = Math.max(
        ringCenterRadius,
        ringInnerRadius + satellite.packRadius,
      );
      ringOuterRadius = Math.max(
        ringOuterRadius,
        placementRadius + satellite.packRadius,
      );

      if (usedAngle === 0) {
        // Center the first satellite cleanly along the horizontal axis.
        ringAnchorOffset = -wedge / 2;
      }

      const angle = usedAngle + wedge / 2 + ringAnchorOffset;
      const offsetX = Math.cos(angle) * placementRadius;
      const offsetY = Math.sin(angle) * placementRadius;

      for (const [id, pos] of satellite.positions) {
        positions.set(id, {
          x: Math.round(pos.x + offsetX),
          y: Math.round(pos.y + offsetY),
        });
      }

      usedAngle += wedge;
    }
  }

  let maxConnectedRadius = compactNodes ? 110 : 220;
  for (const pos of positions.values()) {
    const radius = Math.hypot(pos.x, pos.y);
    if (radius > maxConnectedRadius) maxConnectedRadius = radius;
  }

  // Pack unlinked documents onto adaptive-capacity concentric rings around the
  // connected clusters so large workspaces stay compact and legible.
  if (orphans.length > 0) {
    placeFullCircleRings(
      positions,
      orphans,
      maxConnectedRadius + (compactNodes ? 95 : 190),
      compactNodes ? 85 : 155,
      compactNodes ? 110 : 225,
    );
  }

  return positions;
}

type ComponentLayoutResult = {
  positions: Map<string, GraphPosition>;
  packRadius: number;
};

function layoutConnectedComponent(
  componentIds: string[],
  edges: GraphLayoutEdge[],
  degree: Map<string, number>,
  preferredCenterId: string,
  compactNodes: boolean,
): ComponentLayoutResult {
  const n = componentIds.length;
  const nodePad = compactNodes ? 36 : 96;
  const positions = new Map<string, GraphPosition>();

  if (n === 1) {
    positions.set(componentIds[0]!, { x: 0, y: 0 });
    return { positions, packRadius: nodePad };
  }

  if (n === 2) {
    const halfSpan = compactNodes ? 52 : 108;
    positions.set(componentIds[0]!, { x: -halfSpan, y: 0 });
    positions.set(componentIds[1]!, { x: halfSpan, y: 0 });
    return { positions, packRadius: halfSpan + nodePad };
  }

  const compCenterId = componentIds.includes(preferredCenterId)
    ? preferredCenterId
    : [...componentIds].sort(
        (left, right) =>
          (degree.get(right) ?? 0) - (degree.get(left) ?? 0) ||
          left.localeCompare(right),
      )[0]!;

  const idToIndex = new Map<string, number>();
  const xs = new Float64Array(n);
  const ys = new Float64Array(n);
  const dxs = new Float64Array(n);
  const dys = new Float64Array(n);

  const baseSpread = Math.max(
    compactNodes ? 150 : 220,
    Math.sqrt(n) * (compactNodes ? 85 : 185),
  );

  componentIds.forEach((id, idx) => {
    idToIndex.set(id, idx);
    if (id === compCenterId) {
      xs[idx] = 0;
      ys[idx] = 0;
    } else {
      const r = baseSpread * 0.45 * Math.sqrt((idx + 1) / n);
      const angle = idx * GOLDEN_ANGLE;
      xs[idx] = Math.cos(angle) * r;
      ys[idx] = Math.sin(angle) * r;
    }
  });

  const indexedEdges: Array<[number, number]> = [];
  for (const edge of edges) {
    const s = idToIndex.get(edge.source);
    const t = idToIndex.get(edge.target);
    if (s !== undefined && t !== undefined && s !== t) {
      indexedEdges.push([s, t]);
    }
  }

  const idealDistance = compactNodes ? 95 : 210;
  const gravity = compactNodes ? 0.22 : 0.16;
  const iterations = Math.min(120, Math.max(45, n * 2));
  let temperature = baseSpread * 0.35;

  for (let iter = 0; iter < iterations; iter += 1) {
    dxs.fill(0);
    dys.fill(0);

    // Pairwise repulsion keeping nodes legible and non-overlapping.
    for (let i = 0; i < n; i += 1) {
      for (let j = i + 1; j < n; j += 1) {
        const dx = xs[i]! - xs[j]!;
        const dy = ys[i]! - ys[j]!;
        const dist = Math.sqrt(dx * dx + dy * dy + 1);
        const force = (idealDistance * idealDistance) / dist;
        const fx = (dx / dist) * force;
        const fy = (dy / dist) * force;
        dxs[i]! += fx;
        dys[i]! += fy;
        dxs[j]! -= fx;
        dys[j]! -= fy;
      }
    }

    // Spring attraction along edges.
    for (const [s, t] of indexedEdges) {
      const dx = xs[s]! - xs[t]!;
      const dy = ys[s]! - ys[t]!;
      const dist = Math.sqrt(dx * dx + dy * dy + 1);
      const force = (dist * dist) / (idealDistance * 1.4);
      const fx = (dx / dist) * force;
      const fy = (dy / dist) * force;
      dxs[s]! -= fx;
      dys[s]! -= fy;
      dxs[t]! += fx;
      dys[t]! += fy;
    }

    // Centroid gravity keeping each connected component tight.
    for (let i = 0; i < n; i += 1) {
      dxs[i]! -= xs[i]! * gravity;
      dys[i]! -= ys[i]! * gravity;
    }

    for (let i = 0; i < n; i += 1) {
      const disp = Math.sqrt(dxs[i]! * dxs[i]! + dys[i]! * dys[i]!);
      if (disp > 0) {
        const step = Math.min(disp, temperature);
        xs[i]! += (dxs[i]! / disp) * step;
        ys[i]! += (dys[i]! / disp) * step;
      }
    }

    temperature *= 0.96;
  }

  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  for (let i = 0; i < n; i += 1) {
    if (xs[i]! < minX) minX = xs[i]!;
    if (xs[i]! > maxX) maxX = xs[i]!;
    if (ys[i]! < minY) minY = ys[i]!;
    if (ys[i]! > maxY) maxY = ys[i]!;
  }
  const midX = (minX + maxX) / 2;
  const midY = (minY + maxY) / 2;

  let maxContentRadius = 0;
  componentIds.forEach((id, idx) => {
    const x = xs[idx]! - midX;
    const y = ys[idx]! - midY;
    positions.set(id, { x, y });
    const radius = Math.hypot(x, y);
    if (radius > maxContentRadius) maxContentRadius = radius;
  });

  return {
    positions,
    packRadius: maxContentRadius + nodePad,
  };
}

function computeNodeDegrees(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
): Map<string, number> {
  const degree = new Map(nodes.map((node) => [node.id, 0]));
  for (const edge of edges) {
    if (degree.has(edge.source) && degree.has(edge.target)) {
      degree.set(edge.source, (degree.get(edge.source) ?? 0) + 1);
      if (edge.source !== edge.target) {
        degree.set(edge.target, (degree.get(edge.target) ?? 0) + 1);
      }
    }
  }
  return degree;
}

function computeNodeBounds(
  nodeIds: string[],
  positions: ReadonlyMap<string, GraphPosition>,
  nodeSize: { width: number; height: number },
): GraphBounds {
  if (nodeIds.length === 0) {
    return { x: 0, y: 0, width: 0, height: 0 };
  }
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const id of nodeIds) {
    const pos = positions.get(id);
    if (!pos) continue;
    if (pos.x < minX) minX = pos.x;
    if (pos.y < minY) minY = pos.y;
    if (pos.x + nodeSize.width > maxX) maxX = pos.x + nodeSize.width;
    if (pos.y + nodeSize.height > maxY) maxY = pos.y + nodeSize.height;
  }
  if (!Number.isFinite(minX)) {
    return { x: 0, y: 0, width: 0, height: 0 };
  }
  return {
    x: minX,
    y: minY,
    width: Math.max(1, maxX - minX),
    height: Math.max(1, maxY - minY),
  };
}

function computeRawFitZoom(
  bounds: GraphBounds,
  viewport: { width: number; height: number },
  padding: number,
): number {
  const paddedWidth = Math.max(1, bounds.width) * (1 + 2 * padding);
  const paddedHeight = Math.max(1, bounds.height) * (1 + 2 * padding);
  return Math.min(viewport.width / paddedWidth, viewport.height / paddedHeight);
}

function clampZoom(zoom: number, minZoom: number, maxZoom: number): number {
  if (!Number.isFinite(zoom)) return minZoom;
  return Math.min(maxZoom, Math.max(minZoom, zoom));
}
