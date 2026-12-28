// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import {
  computeGraphFramingTarget,
  computeGraphOverviewLabelScale,
  findConnectedComponents,
  GRAPH_MIN_ZOOM,
  GRAPH_PRIMARY_CLUSTER_MIN_ZOOM,
  layoutDocumentGraph,
  selectVisibleDotLabelIds,
} from "./graph-layout";

describe("layoutDocumentGraph", () => {
  test("positions a single node at the origin", () => {
    const positions = layoutDocumentGraph(
      [{ id: "doc:a", kind: "document" }],
      [],
    );
    expect(positions.get("doc:a")).toEqual({ x: 0, y: 0 });
  });

  test("places focused incoming and outgoing neighbors on opposite sides", () => {
    const positions = layoutDocumentGraph(
      [
        { id: "doc:center", kind: "document" },
        { id: "doc:in", kind: "document" },
        { id: "doc:out", kind: "document" },
      ],
      [
        { source: "doc:in", target: "doc:center" },
        { source: "doc:center", target: "doc:out" },
      ],
      "doc:center",
      { mode: "focus" },
    );
    expect(positions.get("doc:center")).toEqual({ x: 0, y: 0 });
    expect(positions.get("doc:in")!.x).toBeLessThan(0);
    expect(positions.get("doc:out")!.x).toBeGreaterThan(0);
  });

  test("uses force-directed layout for larger graphs and places orphans on an outer ring", () => {
    const connectedNodes = Array.from({ length: 10 }, (_, idx) => ({
      id: `doc:c${idx}`,
      kind: "document" as const,
    }));
    const orphanNodes = Array.from({ length: 4 }, (_, idx) => ({
      id: `doc:o${idx}`,
      kind: "document" as const,
    }));
    const edges = connectedNodes.slice(1).map((node, idx) => ({
      source: connectedNodes[idx]!.id,
      target: node.id,
    }));

    const positions = layoutDocumentGraph(
      [...connectedNodes, ...orphanNodes],
      edges,
      undefined,
      { mode: "force" },
    );

    expect(positions.size).toBe(14);
    for (const pos of positions.values()) {
      expect(Number.isFinite(pos.x)).toBe(true);
      expect(Number.isFinite(pos.y)).toBe(true);
    }

    const maxConnectedRadius = Math.max(
      ...connectedNodes.map((node) => {
        const pos = positions.get(node.id)!;
        return Math.hypot(pos.x, pos.y);
      }),
    );
    const minOrphanRadius = Math.min(
      ...orphanNodes.map((node) => {
        const pos = positions.get(node.id)!;
        return Math.hypot(pos.x, pos.y);
      }),
    );
    expect(minOrphanRadius).toBeGreaterThan(maxConnectedRadius);
  });

  test("is deterministic across repeated invocations", () => {
    const nodes = Array.from({ length: 12 }, (_, idx) => ({
      id: `doc:${idx}`,
      kind: "document" as const,
    }));
    const edges = [
      { source: "doc:0", target: "doc:1" },
      { source: "doc:1", target: "doc:2" },
      { source: "doc:2", target: "doc:3" },
      { source: "doc:0", target: "doc:4" },
      { source: "doc:4", target: "doc:5" },
    ];
    const first = layoutDocumentGraph(nodes, edges, "doc:0", { mode: "force" });
    const second = layoutDocumentGraph(nodes, edges, "doc:0", {
      mode: "force",
    });
    expect([...first.entries()]).toEqual([...second.entries()]);
  });

  test("packs all-orphan workspaces into a compact grid instead of a hollow ring", () => {
    const nodes = Array.from({ length: 48 }, (_, idx) => ({
      id: `doc:${String(idx).padStart(2, "0")}`,
      kind: "document" as const,
    }));
    const positions = layoutDocumentGraph(nodes, [], undefined, {
      mode: "force",
    });
    expect(positions.size).toBe(48);
    // Verify interior nodes exist near the center (not an empty hollow donut)
    const minRadius = Math.min(
      ...[...positions.values()].map((p) => Math.hypot(p.x, p.y)),
    );
    expect(minRadius).toBeLessThan(260);
  });

  test("packs compact dot nodes tighter than full card nodes", () => {
    const nodes = Array.from({ length: 60 }, (_, idx) => ({
      id: `doc:${String(idx).padStart(2, "0")}`,
      kind: "document" as const,
    }));
    const edges = Array.from({ length: 12 }, (_, idx) => ({
      source: nodes[idx]!.id,
      target: nodes[idx + 1]!.id,
    }));
    const cardLayout = layoutDocumentGraph(nodes, edges, undefined, {
      mode: "force",
      compactNodes: false,
    });
    const dotLayout = layoutDocumentGraph(nodes, edges, undefined, {
      mode: "force",
      compactNodes: true,
    });
    const maxCardRadius = Math.max(
      ...[...cardLayout.values()].map((p) => Math.hypot(p.x, p.y)),
    );
    const maxDotRadius = Math.max(
      ...[...dotLayout.values()].map((p) => Math.hypot(p.x, p.y)),
    );
    expect(maxDotRadius).toBeLessThan(maxCardRadius * 0.8);
  });

  test("arranges 30+-node ego graphs on balanced concentric radial arcs with overflow rings", () => {
    const incoming = Array.from({ length: 16 }, (_, idx) => ({
      id: `doc:in-${String(idx).padStart(2, "0")}`,
      kind: "document" as const,
    }));
    const outgoing = Array.from({ length: 16 }, (_, idx) => ({
      id: `doc:out-${String(idx).padStart(2, "0")}`,
      kind: "document" as const,
    }));
    const twoHop = Array.from({ length: 4 }, (_, idx) => ({
      id: `doc:hop2-${idx}`,
      kind: "document" as const,
    }));
    const nodes = [
      { id: "doc:hub", kind: "document" as const },
      ...incoming,
      ...outgoing,
      ...twoHop,
    ];
    const edges = [
      ...incoming.map((node) => ({ source: node.id, target: "doc:hub" })),
      ...outgoing.map((node) => ({ source: "doc:hub", target: node.id })),
      { source: "doc:hop2-0", target: "doc:in-00" },
      { source: "doc:hop2-1", target: "doc:in-01" },
      { source: "doc:out-00", target: "doc:hop2-2" },
      { source: "doc:out-01", target: "doc:hop2-3" },
    ];

    const dotPositions = layoutDocumentGraph(nodes, edges, "doc:hub", {
      mode: "focus",
      compactNodes: true,
    });
    expect(dotPositions.get("doc:hub")).toEqual({ x: 0, y: 0 });

    const inRadii = incoming.map((node) => {
      const pos = dotPositions.get(node.id)!;
      expect(pos.x).toBeLessThan(0);
      return Math.round(Math.hypot(pos.x, pos.y));
    });
    const outRadii = outgoing.map((node) => {
      const pos = dotPositions.get(node.id)!;
      expect(pos.x).toBeGreaterThan(0);
      return Math.round(Math.hypot(pos.x, pos.y));
    });
    // 16 > 12 overflows onto both ring 1 (180px) and ring 2 (280px).
    expect(inRadii.some((r) => Math.abs(r - 180) <= 2)).toBe(true);
    expect(inRadii.some((r) => Math.abs(r - 280) <= 2)).toBe(true);
    expect(outRadii.some((r) => Math.abs(r - 180) <= 2)).toBe(true);
    expect(outRadii.some((r) => Math.abs(r - 280) <= 2)).toBe(true);

    // 2-hop nodes sit strictly outside 1-hop rings.
    for (const node of twoHop) {
      const pos = dotPositions.get(node.id)!;
      expect(Math.hypot(pos.x, pos.y)).toBeGreaterThan(320);
    }

    // Balanced 1-hop bounding box instead of a 4800px vertical column.
    const oneHopPositions = [...incoming, ...outgoing].map((node) =>
      dotPositions.get(node.id)!,
    );
    const width =
      Math.max(...oneHopPositions.map((p) => p.x)) -
      Math.min(...oneHopPositions.map((p) => p.x));
    const height =
      Math.max(...oneHopPositions.map((p) => p.y)) -
      Math.min(...oneHopPositions.map((p) => p.y));
    expect(height).toBeLessThan(700);
    expect(height / Math.max(1, width)).toBeLessThan(1.3);

    // Non-compact card mode uses 280px / 500px rings with pairwise non-overlapping
    // 184x104 card bounds (even with 16 incoming + 16 outgoing neighbors).
    const cardPositions = layoutDocumentGraph(nodes, edges, "doc:hub", {
      mode: "focus",
      compactNodes: false,
    });
    const cardInRadii = incoming.map((node) => {
      const pos = cardPositions.get(node.id)!;
      return Math.round(Math.hypot(pos.x, pos.y));
    });
    expect(cardInRadii.some((r) => Math.abs(r - 280) <= 2)).toBe(true);
    expect(cardInRadii.some((r) => Math.abs(r - 500) <= 2)).toBe(true);
    const cardEntries = [...cardPositions.entries()];
    for (let i = 0; i < cardEntries.length; i += 1) {
      const [idA, posA] = cardEntries[i]!;
      for (let j = i + 1; j < cardEntries.length; j += 1) {
        const [idB, posB] = cardEntries[j]!;
        const overlapsX = Math.abs(posA.x - posB.x) < 184;
        const overlapsY = Math.abs(posA.y - posB.y) < 104;
        expect(
          overlapsX && overlapsY,
          `card overlap between ${idA} and ${idB}`,
        ).toBe(false);
      }
    }

    // Compact right-rail Local Graph mode keeps a 24-node skewed hub within
    // >= 0.65 fit zoom on narrow desktop right rails (305px at 1280x800).
    const skewedNodes = [
      { id: "doc:hub", kind: "document" as const },
      ...incoming.slice(0, 16),
      ...outgoing.slice(0, 8),
    ];
    const skewedEdges = [
      ...incoming.slice(0, 16).map((node) => ({
        source: node.id,
        target: "doc:hub",
      })),
      ...outgoing.slice(0, 8).map((node) => ({
        source: "doc:hub",
        target: node.id,
      })),
    ];
    const railPositions = layoutDocumentGraph(
      skewedNodes,
      skewedEdges,
      "doc:hub",
      {
        mode: "focus",
        compactNodes: true,
        compactSurface: true,
      },
    );
    const railFraming = computeGraphFramingTarget(
      skewedNodes,
      skewedEdges,
      railPositions,
      { width: 305, height: 384 },
      { compactNodes: true, padding: 0.12, maxZoom: 1.05 },
    );
    expect(railFraming.estimatedFullZoom).toBeGreaterThanOrEqual(0.65);
  });

  test("packs disconnected satellite islands tightly around the primary component without outlier voids", () => {
    const primaryNodes = Array.from({ length: 40 }, (_, idx) => ({
      id: `doc:p${String(idx).padStart(2, "0")}`,
      kind: "document" as const,
    }));
    const islandNodes = [
      { id: "doc:island-a", kind: "document" as const },
      { id: "doc:island-b", kind: "document" as const },
    ];
    const edges = [
      ...primaryNodes.slice(1).map((node, idx) => ({
        source: primaryNodes[Math.floor(idx / 3)]!.id,
        target: node.id,
      })),
      { source: "doc:island-a", target: "doc:island-b" },
    ];
    const allNodes = [...primaryNodes, ...islandNodes];

    const components = findConnectedComponents(allNodes, edges);
    expect(components).toHaveLength(2);
    expect(components[0]).toHaveLength(40);
    expect(components[1]).toHaveLength(2);

    const positions = layoutDocumentGraph(allNodes, edges, undefined, {
      mode: "force",
      compactNodes: true,
    });
    const primaryMaxRadius = Math.max(
      ...primaryNodes.map((node) => {
        const p = positions.get(node.id)!;
        return Math.hypot(p.x, p.y);
      }),
    );
    const islandRadii = islandNodes.map((node) => {
      const p = positions.get(node.id)!;
      return Math.hypot(p.x, p.y);
    });
    // Island sits strictly outside primary cluster yet tightly packed (no drift).
    expect(Math.min(...islandRadii)).toBeGreaterThan(primaryMaxRadius);
    expect(Math.max(...islandRadii)).toBeLessThan(primaryMaxRadius + 320);
  });

  test("frames primary connected cluster at >= 0.45 when primary holds >= 50% and full fit would drop below 0.45", () => {
    const primaryNodes = Array.from({ length: 24 }, (_, idx) => ({
      id: `doc:p${idx}`,
      kind: "document" as const,
    }));
    const satelliteNodes = Array.from({ length: 6 }, (_, idx) => ({
      id: `doc:s${idx}`,
      kind: "document" as const,
    }));
    const allNodes = [...primaryNodes, ...satelliteNodes];
    const edges = [
      ...primaryNodes.slice(1).map((node) => ({
        source: primaryNodes[0]!.id,
        target: node.id,
      })),
      { source: "doc:s0", target: "doc:s1" },
      { source: "doc:s2", target: "doc:s3" },
      { source: "doc:s4", target: "doc:s5" },
    ];

    // Simulate a wide layout where satellites push full fit below 0.45.
    const positions = new Map<string, { x: number; y: number }>();
    primaryNodes.forEach((node, idx) => {
      const angle = (idx / primaryNodes.length) * Math.PI * 2;
      positions.set(node.id, {
        x: Math.round(Math.cos(angle) * 320),
        y: Math.round(Math.sin(angle) * 320),
      });
    });
    satelliteNodes.forEach((node, idx) => {
      positions.set(node.id, { x: 2600 + idx * 80, y: 0 });
    });

    const framing = computeGraphFramingTarget(
      allNodes,
      edges,
      positions,
      { width: 1000, height: 700 },
      { compactNodes: true, minZoom: GRAPH_MIN_ZOOM },
    );
    expect(framing.mode).toBe("primary-cluster");
    expect(framing.estimatedFullZoom).toBeLessThan(
      GRAPH_PRIMARY_CLUSTER_MIN_ZOOM,
    );
    expect(framing.estimatedTargetZoom).toBeGreaterThanOrEqual(
      GRAPH_PRIMARY_CLUSTER_MIN_ZOOM,
    );
    expect(framing.nodeIds).toHaveLength(24);
  });

  test("falls back to full-graph framing instead of forcibly inflating zoom and cropping large connected clusters", () => {
    const primaryNodes = Array.from({ length: 110 }, (_, idx) => ({
      id: `doc:p${String(idx).padStart(3, "0")}`,
      kind: "document" as const,
    }));
    const edges = primaryNodes.slice(1).map((node, idx) => ({
      source: primaryNodes[Math.floor(idx / 3)]!.id,
      target: node.id,
    }));
    const positions = new Map<string, { x: number; y: number }>();
    primaryNodes.forEach((node, idx) => {
      const col = idx % 11;
      const row = Math.floor(idx / 11);
      positions.set(node.id, { x: col * 240, y: row * 200 });
    });

    const framing = computeGraphFramingTarget(
      primaryNodes,
      edges,
      positions,
      { width: 1000, height: 680 },
      { compactNodes: true, minZoom: GRAPH_MIN_ZOOM },
    );

    expect(framing.mode).toBe("full");
    expect(framing.nodeIds).toHaveLength(110);
    expect(framing.estimatedTargetZoom).toBeLessThan(
      GRAPH_PRIMARY_CLUSTER_MIN_ZOOM,
    );
  });

  test("culls colliding true screen-space dot label capsules across zoom levels and reveals more labels on zoom", () => {
    const denseCandidates = Array.from({ length: 24 }, (_, idx) => ({
      id: `doc:${String(idx).padStart(2, "0")}`,
      position: {
        x: Math.cos((idx / 24) * Math.PI * 2) * 140,
        y: Math.sin((idx / 24) * Math.PI * 2) * 140,
      },
      label: `Network Service Node ${idx}`,
      priority: idx === 0 ? 3_000 : 1_000 + (24 - idx),
      eligibleAtAnyZoom: true,
      alwaysKeep: idx === 0,
    }));

    const assertNoScreenSpaceOverlap = (
      visibleIds: Set<string>,
      zoom: number,
      compact: boolean,
    ) => {
      const scale = computeGraphOverviewLabelScale(zoom, compact);
      const effectiveScale = scale * zoom;
      const maxWidth = (compact ? 136 : 184) * effectiveScale;
      const height = 22 * effectiveScale;
      const rects = denseCandidates
        .filter((candidate) => visibleIds.has(candidate.id))
        .map((candidate) => {
          const width = Math.min(
            maxWidth,
            Math.max(44, candidate.label.trim().length * 6.8 + 18) *
              effectiveScale,
          );
          const centerX = (candidate.position.x + 14) * zoom;
          const top = (candidate.position.y + 34) * zoom;
          return {
            left: centerX - width / 2,
            right: centerX + width / 2,
            top,
            bottom: top + height,
          };
        });
      for (let i = 0; i < rects.length; i += 1) {
        for (let j = i + 1; j < rects.length; j += 1) {
          const a = rects[i];
          const b = rects[j];
          const overlaps =
            a.right > b.left &&
            a.left < b.right &&
            a.bottom > b.top &&
            a.top < b.bottom;
          expect(overlaps).toBe(false);
        }
      }
    };

    const lowZoom = selectVisibleDotLabelIds(denseCandidates, {
      zoom: 0.55,
      compact: true,
    });
    const highZoom = selectVisibleDotLabelIds(denseCandidates, {
      zoom: 1.8,
      compact: true,
    });
    const overviewZoom = selectVisibleDotLabelIds(denseCandidates, {
      zoom: 0.3,
      compact: false,
    });

    expect(lowZoom.has("doc:00")).toBe(true);
    expect(lowZoom.size).toBeLessThan(denseCandidates.length);
    expect(highZoom.size).toBeGreaterThan(lowZoom.size);
    assertNoScreenSpaceOverlap(lowZoom, 0.55, true);
    assertNoScreenSpaceOverlap(highZoom, 1.8, true);
    assertNoScreenSpaceOverlap(overviewZoom, 0.3, false);
  });
});
