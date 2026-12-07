// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import { layoutDocumentGraph } from "./graph-layout";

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
});
