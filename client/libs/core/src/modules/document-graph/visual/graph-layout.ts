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

const GOLDEN_ANGLE = Math.PI * (3 - Math.sqrt(5));

/**
 * Deterministic graph layout supporting both compact focused local graphs
 * (radial/column rings around the focus document) and larger workspace graphs
 * (bounded Fruchterman-Reingold force-directed simulation with an outer orphan
 * ring so unlinked documents never obscure connected clusters).
 */
export function layoutDocumentGraph(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  preferredCenterId?: string,
  options?: { mode?: "focus" | "force"; compactNodes?: boolean },
): Map<string, GraphPosition> {
  const positions = new Map<string, GraphPosition>();
  if (nodes.length === 0) return positions;
  if (nodes.length === 1) {
    positions.set(nodes[0]!.id, { x: 0, y: 0 });
    return positions;
  }

  const degree = new Map(nodes.map((node) => [node.id, 0]));
  for (const edge of edges) {
    if (degree.has(edge.source) && degree.has(edge.target)) {
      degree.set(edge.source, (degree.get(edge.source) ?? 0) + 1);
      degree.set(edge.target, (degree.get(edge.target) ?? 0) + 1);
    }
  }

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
    return layoutFocusedRings(nodes, edges, center);
  }

  return layoutForceDirected(
    nodes,
    edges,
    degree,
    center.id,
    Boolean(options?.compactNodes),
  );
}

function layoutFocusedRings(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  center: GraphLayoutNode,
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

  const directIncoming = remaining.filter((node) => incomingIds.has(node.id));
  const directOutgoing = remaining.filter(
    (node) => !incomingIds.has(node.id) && outgoingIds.has(node.id),
  );
  const directIds = new Set([
    ...directIncoming.map((n) => n.id),
    ...directOutgoing.map((n) => n.id),
  ]);
  const outer = remaining.filter((node) => !directIds.has(node.id));

  placeColumn(positions, directIncoming, -260, 160);
  placeColumn(positions, directOutgoing, 260, 160);

  if (outer.length > 0) {
    const outerRadius = 480;
    const sortedOuter = [...outer].sort((a, b) => a.id.localeCompare(b.id));
    sortedOuter.forEach((node, index) => {
      const angle = (index / sortedOuter.length) * Math.PI * 2 - Math.PI / 2;
      positions.set(node.id, {
        x: Math.round(Math.cos(angle) * outerRadius),
        y: Math.round(Math.sin(angle) * outerRadius),
      });
    });
  }

  return positions;
}

function layoutForceDirected(
  nodes: GraphLayoutNode[],
  edges: GraphLayoutEdge[],
  degree: Map<string, number>,
  centerId: string,
  compactNodes: boolean,
): Map<string, GraphPosition> {
  const positions = new Map<string, GraphPosition>();
  const connected = nodes
    .filter((node) => (degree.get(node.id) ?? 0) > 0 || node.id === centerId)
    .sort((a, b) => a.id.localeCompare(b.id));
  const orphans = nodes
    .filter((node) => (degree.get(node.id) ?? 0) === 0 && node.id !== centerId)
    .sort((a, b) => a.id.localeCompare(b.id));

  // When almost the entire workspace consists of unlinked documents, pack all
  // nodes into a tight centered grid instead of a giant hollow donut ring.
  if (edges.length === 0 && orphans.length > 0) {
    const allSorted = [...connected, ...orphans].sort((a, b) =>
      a.id.localeCompare(b.id),
    );
    const cols = Math.max(3, Math.ceil(Math.sqrt(allSorted.length * 1.45)));
    const rows = Math.ceil(allSorted.length / cols);
    const stepX = compactNodes ? 140 : 240;
    const stepY = compactNodes ? 64 : 115;
    allSorted.forEach((node, idx) => {
      const col = idx % cols;
      const row = Math.floor(idx / cols);
      positions.set(node.id, {
        x: Math.round((col - (cols - 1) / 2) * stepX),
        y: Math.round((row - (rows - 1) / 2) * stepY),
      });
    });
    return positions;
  }

  const n = connected.length;
  const idToIndex = new Map<string, number>();
  const xs = new Float64Array(n);
  const ys = new Float64Array(n);
  const dxs = new Float64Array(n);
  const dys = new Float64Array(n);

  const baseSpread = Math.max(
    compactNodes ? 180 : 240,
    Math.sqrt(Math.max(1, n)) * (compactNodes ? 130 : 200),
  );
  connected.forEach((node, idx) => {
    idToIndex.set(node.id, idx);
    if (node.id === centerId) {
      xs[idx] = 0;
      ys[idx] = 0;
    } else {
      const r = baseSpread * 0.45 * Math.sqrt((idx + 1) / Math.max(1, n));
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

  const idealDistance = compactNodes ? 145 : 240;
  const iterations = Math.min(120, Math.max(40, n * 2));
  let temperature = baseSpread * 0.35;

  for (let iter = 0; iter < iterations; iter += 1) {
    dxs.fill(0);
    dys.fill(0);

    // Pairwise repulsion keeping card nodes non-overlapping.
    for (let i = 0; i < n; i += 1) {
      for (let j = i + 1; j < n; j += 1) {
        const dx = xs[i]! - xs[j]!;
        const dy = ys[i]! - ys[j]!;
        const distSq = dx * dx + dy * dy + 1;
        const dist = Math.sqrt(distSq);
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

    // Center gravity keeping disconnected components compact.
    for (let i = 0; i < n; i += 1) {
      dxs[i]! -= xs[i]! * 0.14;
      dys[i]! -= ys[i]! * 0.14;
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

  let maxRadius = compactNodes ? 150 : 220;
  connected.forEach((node, idx) => {
    const x = Math.round(xs[idx]!);
    const y = Math.round(ys[idx]!);
    positions.set(node.id, { x, y });
    const radius = Math.hypot(x, y);
    if (radius > maxRadius) maxRadius = radius;
  });

  // Pack unlinked documents onto adaptive-capacity concentric rings around the
  // connected cluster so large workspaces stay compact and legible.
  if (orphans.length > 0) {
    let placed = 0;
    let ring = 0;
    const baseRingRadius = maxRadius + (compactNodes ? 130 : 200);
    const ringStep = compactNodes ? 105 : 155;
    const arcSpacing = compactNodes ? 135 : 225;
    while (placed < orphans.length) {
      const r = baseRingRadius + ring * ringStep;
      const capacity = Math.max(8, Math.floor((2 * Math.PI * r) / arcSpacing));
      const countInRing = Math.min(capacity, orphans.length - placed);
      const angleOffset = (ring % 2) * (Math.PI / Math.max(1, countInRing));
      for (let i = 0; i < countInRing; i += 1) {
        const node = orphans[placed + i]!;
        const angle =
          (i / Math.max(1, countInRing)) * Math.PI * 2 + angleOffset;
        positions.set(node.id, {
          x: Math.round(Math.cos(angle) * r),
          y: Math.round(Math.sin(angle) * r),
        });
      }
      placed += countInRing;
      ring += 1;
    }
  }

  return positions;
}

function placeColumn(
  positions: Map<string, GraphPosition>,
  nodes: GraphLayoutNode[],
  x: number,
  spacingY: number,
) {
  [...nodes]
    .sort((left, right) => left.id.localeCompare(right.id))
    .forEach((node, index) => {
      positions.set(node.id, {
        x,
        y: Math.round((index - (nodes.length - 1) / 2) * spacingY),
      });
    });
}
