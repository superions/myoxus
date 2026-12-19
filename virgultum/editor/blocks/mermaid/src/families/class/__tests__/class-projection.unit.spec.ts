// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import mermaid from "mermaid";
import { describe, expect, test } from "vitest";

import { parseMermaidClassSource } from "../../../engine/class/index.js";
import { formatClassMemberDisplayText } from "../class-projection.js";
import { classProjectionBinding } from "../gfx-data.js";
import { classGfxHooks } from "../runtime.js";
import {
  applyClassGfxVisualToSource,
  reconcileClassVisual,
} from "../source-application.js";
import { classModelToVisual } from "../visual-model.js";

describe("Class namespace layout and method generic display", () => {
  test("formats generic tildes as angle brackets for display while preserving source roundtrip", async () => {
    mermaid.initialize({ startOnLoad: false });
    expect(formatClassMemberDisplayText("+findById(id: Uuid) Option~T~")).toBe(
      "+findById(id: Uuid) Option<T>",
    );
    expect(
      formatClassMemberDisplayText("+load() Map~String, List~User~~"),
    ).toBe("+load() Map<String, List<User>>");
    expect(
      formatClassMemberDisplayText("~internal(items: List~T~) Option~T~"),
    ).toBe("~internal(items: List<T>) Option<T>");
    expect(formatClassMemberDisplayText("~packageCount: int")).toBe(
      "~packageCount: int",
    );

    const source = [
      "classDiagram",
      "  class Repository~T~ {",
      "    +findById(id: Uuid) Option~T~",
      "  }",
      "",
    ].join("\n");
    await expect(mermaid.parse(source)).resolves.toBeTruthy();

    const model = parseMermaidClassSource(source)!;
    const visual = classModelToVisual(model);
    const repo = visual.nodes.find(
      (n) => classProjectionBinding(n)?.sourceId === "Repository",
    )!;
    const methodDetail = repo.details!.find((d) => d.kind === "operation")!;

    expect(methodDetail.label).toBe("+findById(id: Uuid) Option~T~");
    const projected = classGfxHooks.hooks.nodeDetailElementProjection!(
      visual,
      repo,
      methodDetail,
    );
    expect(projected.text).toBe("+findById(id: Uuid) Option<T>");
    expect(applyClassGfxVisualToSource(source, visual)).toBe(source);
  });

  test("positions empty and populated namespaces with clear header padding and zero overlap", async () => {
    mermaid.initialize({ startOnLoad: false });
    const emptyNsSource = [
      "classDiagram",
      "  class Repository~T~ {",
      "    +findById(id: Uuid) Option~T~",
      "  }",
      "  namespace Namespace1 {",
      "  }",
      "",
    ].join("\n");
    const emptyNsVisual = classModelToVisual(
      parseMermaidClassSource(emptyNsSource)!,
    );
    const repo = emptyNsVisual.nodes.find(
      (n) => classProjectionBinding(n)?.sourceId === "Repository",
    )!;
    const emptyNs = emptyNsVisual.subgraphs!.find(
      (g) => g.title === "Namespace1",
    )!;
    expect(emptyNs.x).toBeGreaterThanOrEqual(repo.x + repo.width);

    const populatedSource = [
      "classDiagram",
      "  namespace Domain {",
      "    class Repository~T~ {",
      "      +findById(id: Uuid) Option~T~",
      "    }",
      "  }",
      "  class Controller",
      "",
    ].join("\n");
    await expect(mermaid.parse(populatedSource)).resolves.toBeTruthy();
    const populatedVisual = classModelToVisual(
      parseMermaidClassSource(populatedSource)!,
    );
    const domainNs = populatedVisual.subgraphs!.find(
      (g) => g.title === "Domain",
    )!;
    const domainRepo = populatedVisual.nodes.find(
      (n) => classProjectionBinding(n)?.sourceId === "Repository",
    )!;
    const controller = populatedVisual.nodes.find(
      (n) => classProjectionBinding(n)?.sourceId === "Controller",
    )!;

    expect(domainRepo.y - domainNs.y).toBeGreaterThanOrEqual(48);
    expect(domainNs.y).toBeGreaterThanOrEqual(48);
    expect(controller.y).toBeGreaterThan(domainNs.y + domainNs.height);

    // Adding an empty namespace after live editing must not overlap moved classes
    const reconciled = reconcileClassVisual(
      emptyNsVisual,
      classModelToVisual(
        parseMermaidClassSource(
          "classDiagram\n  class Repository~T~ {\n    +findById(id: Uuid) Option~T~\n  }\n",
        )!,
      ),
    );
    const reconciledRepo = reconciled.nodes.find(
      (n) => classProjectionBinding(n)?.sourceId === "Repository",
    )!;
    const reconciledNs = reconciled.subgraphs!.find(
      (g) => g.title === "Namespace1",
    )!;
    expect(reconciledNs.x).toBeGreaterThanOrEqual(
      reconciledRepo.x + reconciledRepo.width,
    );
  });
});
