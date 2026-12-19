// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import mermaid from "mermaid";
import { describe, expect, test } from "vitest";

import {
  editSequenceParticipant,
  parseMermaidSequenceSource,
} from "../../../engine/sequence/index.js";
import { sequenceModelToVisual } from "../visual-model.js";
import { sequenceBranchElementProjection } from "../fragment-projection.js";
import { sequenceFamilyPayload, sequenceNodeBinding } from "../gfx-data.js";

describe("Sequence participant keyword rewrite, fragment labels, and empty boxes", () => {
  test("rewrites actor to participant cleanly instead of emitting actor@{type: participant}", async () => {
    mermaid.initialize({ startOnLoad: false });
    const source =
      "sequenceDiagram\n  actor User as Customer\n  participant API\n  User->>API: Request\n";
    const model = parseMermaidSequenceSource(source)!;
    const user = model.participants.find((p) => p.id === "User")!;

    const result = editSequenceParticipant(model, user.sourceKey, {
      type: "participant",
    });
    expect(result.status).toBe("changed");
    expect(result.source).toContain("  participant User as Customer\n");
    expect(result.source).not.toContain("@{type: participant}");
    expect(result.model.participants.find((p) => p.id === "User")?.type).toBe(
      "participant",
    );
    await expect(mermaid.parse(result.source)).resolves.toBeTruthy();
  });

  test("pads alt/else fragment branch headers and places empty boxes clear of unrelated participants", async () => {
    mermaid.initialize({ startOnLoad: false });
    const source = [
      "sequenceDiagram",
      "  actor User as Customer",
      "  participant API",
      "  box Empty Group",
      "  end",
      "  User->>API: Request",
      "  alt Success",
      "    API-->>User: 200 OK",
      "  else Otherwise",
      "    API-->>User: 500 Error",
      "  end",
      "",
    ].join("\n");
    await expect(mermaid.parse(source)).resolves.toBeTruthy();

    const model = parseMermaidSequenceSource(source)!;
    const visual = sequenceModelToVisual(model);

    const participants = visual.nodes.filter((n) => {
      const binding = sequenceNodeBinding(n);
      return binding?.role === "participant" && !binding.mirror;
    });
    const emptyBox = (visual.subgraphs ?? []).find(
      (g) => sequenceFamilyPayload(g)?.role === "box",
    )!;
    expect(emptyBox).toBeDefined();
    const rightmostParticipant = Math.max(
      ...participants.map((p) => p.x + p.width),
    );
    expect(emptyBox.x).toBeGreaterThan(rightmostParticipant);

    const branches = visual.nodes.filter(
      (n) => sequenceNodeBinding(n)?.role === "branch",
    );
    expect(branches.map((b) => b.displayLabel)).toEqual([
      "alt · Success",
      "else · Otherwise",
    ]);
    for (const branch of branches) {
      const projection = sequenceBranchElementProjection(visual, branch);
      expect(projection.radius).toBe(0);
      expect(projection.padding[1]).toBeGreaterThanOrEqual(12);
      expect(branch.x + branch.width).toBeLessThanOrEqual(emptyBox.x);
    }
  });
});
