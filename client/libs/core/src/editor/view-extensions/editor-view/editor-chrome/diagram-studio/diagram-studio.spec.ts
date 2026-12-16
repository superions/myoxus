// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  addMermaidArchitectureEdge,
  addMermaidArchitectureService,
  addMindmapNode,
  generateMermaidArchitectureSource,
  parseMermaidArchitectureSource,
  parseMermaidSequenceSource,
  readC4ProjectionModel,
  readClassProjectionModel,
  readErProjectionModel,
  readMindmapProjectionModel,
  readSequenceProjectionModel,
  readStateProjectionModel,
  runC4Command,
  runClassCommand,
  runErCommand,
  runSequenceCommand,
  runStateCommand,
} from "@virgultum/block-mermaid";
import { describe, expect, test } from "vitest";
import { ArchitectureStudioController } from "./architecture/controller";
import { C4StudioController } from "./c4/controller";
import { ClassStudioController } from "./class/controller";
import { ErStudioController } from "./er/controller";
import { MindmapStudioController } from "./mindmap/controller";
import { SequenceStudioController } from "./sequence/controller";
import { StateStudioController } from "./state/controller";
import {
  ENABLED_DIAGRAM_STUDIO_FAMILIES,
  isDiagramStudioMeta,
  isFlowchartStudioMeta,
  resolveDiagramStudioFamily,
} from "./studio-meta";

describe("diagram studio metadata resolution and Wave 1 contracts", () => {
  test("resolves all 8 target Mermaid studio families across catalog IDs and Mermaid parser aliases", () => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      ["flowchart", "flowchart"],
      ["flowchart-elk", "flowchart"],
      ["sequence", "sequence"],
      ["sequenceDiagram", "sequence"],
      ["architecture", "architecture"],
      ["architecture-beta", "architecture"],
      ["c4", "c4"],
      ["C4Context", "c4"],
      ["C4Container", "c4"],
      ["C4Component", "c4"],
      ["C4Dynamic", "c4"],
      ["C4Deployment", "c4"],
      ["er", "er"],
      ["erDiagram", "er"],
      ["mindmap", "mindmap"],
      ["state", "state"],
      ["stateDiagram", "state"],
      ["stateDiagram-v2", "state"],
      ["class", "class"],
      ["classDiagram", "class"],
      ["classDiagram-v2", "class"],
    ];

    for (const [diagramType, expected] of cases) {
      expect(
        resolveDiagramStudioFamily({ diagramFormat: "mermaid", diagramType }),
      ).toBe(expected);
    }
  });

  test("rejects non-Mermaid formats, unknown Mermaid types, and empty metadata", () => {
    expect(
      resolveDiagramStudioFamily({
        diagramFormat: "bpmn",
        diagramType: "bpmn",
      }),
    ).toBeNull();
    expect(
      resolveDiagramStudioFamily({
        diagramFormat: "mermaid",
        diagramType: "gantt",
      }),
    ).toBeNull();
    expect(resolveDiagramStudioFamily({})).toBeNull();
    expect(resolveDiagramStudioFamily(null)).toBeNull();
    expect(resolveDiagramStudioFamily(undefined)).toBeNull();
  });

  test("activates studio chrome for Flowchart and all Wave 1 & Wave 2 families", () => {
    for (const family of [
      "flowchart",
      "sequence",
      "architecture",
      "c4",
      "er",
      "mindmap",
      "state",
      "class",
    ] as const) {
      expect(ENABLED_DIAGRAM_STUDIO_FAMILIES.has(family)).toBe(true);
      expect(
        isDiagramStudioMeta({
          diagramFormat: "mermaid",
          diagramType: family,
        }),
      ).toBe(true);
    }
    expect(
      isFlowchartStudioMeta({
        diagramFormat: "mermaid",
        diagramType: "flowchart-elk",
      }),
    ).toBe(true);
    expect(
      isFlowchartStudioMeta({
        diagramFormat: "mermaid",
        diagramType: "sequence",
      }),
    ).toBe(false);
    expect(
      isDiagramStudioMeta({
        diagramFormat: "mermaid",
        diagramType: "gantt",
      }),
    ).toBe(false);
  });

  test("Wave 1 controllers expose safe null-host snapshots", () => {
    const sequence = new SequenceStudioController(null);
    expect(sequence.getSnapshot().hasOwner).toBe(false);
    expect(sequence.getSnapshot().participants).toEqual([]);
    expect(sequence.applySource("sequenceDiagram\n")).toEqual({
      ok: false,
      error: "Read-only diagram",
    });
    sequence.dispose();

    const arch = new ArchitectureStudioController(null);
    expect(arch.getSnapshot().hasOwner).toBe(false);
    expect(arch.getSnapshot().nodes).toEqual([]);
    arch.dispose();

    const c4 = new C4StudioController(null);
    expect(c4.getSnapshot().hasOwner).toBe(false);
    expect(c4.getSnapshot().header).toBe("C4Context");
    c4.dispose();

    const er = new ErStudioController(null);
    expect(er.getSnapshot().hasOwner).toBe(false);
    expect(er.getSnapshot().direction).toBe("TB");
    er.dispose();

    const mindmap = new MindmapStudioController(null);
    expect(mindmap.getSnapshot().hasOwner).toBe(false);
    expect(mindmap.getSnapshot().nodes).toEqual([]);
    mindmap.dispose();

    const state = new StateStudioController(null);
    expect(state.getSnapshot().hasOwner).toBe(false);
    expect(state.getSnapshot().direction).toBe("TB");
    state.dispose();

    const cls = new ClassStudioController(null);
    expect(cls.getSnapshot().hasOwner).toBe(false);
    expect(cls.getSnapshot().direction).toBe("TB");
    cls.dispose();
  });

  test("Wave 1 blank-start command round-trips produce valid parsed domain models", () => {
    // Sequence: blank -> 2 participants -> 1 message
    const seq0 = readSequenceProjectionModel("sequenceDiagram\n");
    expect(seq0?.participants).toHaveLength(0);
    const seq1 = runSequenceCommand(seq0!, "addSequenceParticipant", [
      { id: "User", label: "User", type: "actor" },
    ]);
    expect(seq1.status).toBe("changed");
    const seq2 = runSequenceCommand(seq1.model, "addSequenceParticipant", [
      { id: "Api", label: "API", type: "participant" },
    ]);
    const seq3 = runSequenceCommand(seq2.model, "addSequenceMessage", [
      {
        from: "User",
        to: "Api",
        arrow: "->>",
        label: "Login",
        centralFrom: false,
        centralTo: false,
      },
      {},
    ]);
    const seqReparsed = parseMermaidSequenceSource(seq3.source);
    expect(seqReparsed?.participants).toHaveLength(2);
    expect(seqReparsed?.messages).toHaveLength(1);
    expect(seqReparsed?.messages[0]?.label).toBe("Login");

    // Architecture: blank -> 2 services -> 1 edge
    const arch0 = parseMermaidArchitectureSource("architecture-beta\n");
    expect(arch0?.services).toHaveLength(0);
    const arch1 = addMermaidArchitectureService(arch0!, {
      id: "web",
      hasIcon: true,
      icon: "cloud",
      iconKind: "icon",
      hasLabel: true,
      label: "Web",
    });
    const arch2 = addMermaidArchitectureService(arch1.model, {
      id: "db",
      hasIcon: true,
      icon: "database",
      iconKind: "icon",
      hasLabel: true,
      label: "DB",
    });
    const arch3 = addMermaidArchitectureEdge(arch2.model, "web", "db", {
      fromPort: "R",
      toPort: "L",
      toArrow: true,
    });
    const archSource = generateMermaidArchitectureSource(arch3.model);
    const archReparsed = parseMermaidArchitectureSource(archSource);
    expect(archReparsed?.services).toHaveLength(2);
    expect(archReparsed?.edges).toHaveLength(1);

    // C4: blank -> Person + System -> Rel
    const c40 = readC4ProjectionModel("C4Context\n");
    expect(c40?.elements).toHaveLength(0);
    const c41 = runC4Command(c40!, "createC4Element", [
      { kind: "Person", label: "Customer", target: { parentKey: null } },
    ]);
    const c42 = runC4Command(c41.model, "createC4Element", [
      { kind: "System", label: "Portal", target: { parentKey: null } },
    ]);
    const c43 = runC4Command(c42.model, "createC4Relationship", [
      {
        from: c42.model.elements[0]!.alias,
        to: c42.model.elements[1]!.alias,
        kind: "Rel",
        label: "Uses",
        target: { parentKey: null },
      },
    ]);
    const c4Reparsed = readC4ProjectionModel(c43.source);
    expect(c4Reparsed?.elements).toHaveLength(2);
    expect(c4Reparsed?.relationships).toHaveLength(1);

    // ER: blank -> 2 entities + PK attribute -> relationship
    const er0 = readErProjectionModel("erDiagram\n");
    expect(er0?.entities).toHaveLength(0);
    const er1 = runErCommand(er0!, "addErEntity", [{ id: "CUSTOMER" }]);
    const er1Attr = runErCommand(er1.model, "addErAttribute", [
      "CUSTOMER",
      { name: "id", type: "uuid", keys: ["PK"] },
    ]);
    const er2 = runErCommand(er1Attr.model, "addErEntity", [{ id: "ORDER" }]);
    const er3 = runErCommand(er2.model, "addErRelationship", [
      {
        from: "CUSTOMER",
        to: "ORDER",
        cardinalityA: "exactly-one",
        cardinalityB: "zero-or-many",
        identification: "--",
        label: "places",
      },
    ]);
    const erReparsed = readErProjectionModel(er3.source);
    expect(erReparsed?.entities).toHaveLength(2);
    expect(erReparsed?.entities[0]?.attributes).toHaveLength(1);
    expect(erReparsed?.relationships).toHaveLength(1);

    // Mindmap: blank -> root -> child
    const mm0 = readMindmapProjectionModel("mindmap\n");
    expect(mm0?.nodes).toHaveLength(0);
    const mm1 = addMindmapNode(mm0!, "Central Topic", undefined, "rounded");
    expect(mm1.changed).toBe(true);
    const mm2 = addMindmapNode(mm1.model, "Branch A", mm1.selection, "default");
    const mmReparsed = readMindmapProjectionModel(mm2.source);
    expect(mmReparsed?.nodes).toHaveLength(2);

    // State: blank -> 2 states -> start terminal + transition
    const st0 = readStateProjectionModel("stateDiagram-v2\n");
    expect(st0?.states).toHaveLength(0);
    const st1 = runStateCommand(st0!, "addState", [
      { id: "Draft", label: "Draft" },
    ]);
    const st2 = runStateCommand(st1.model, "addState", [
      { id: "Published", label: "Published" },
    ]);
    const st3 = runStateCommand(st2.model, "addStateTerminal", [
      { kind: "start", target: "Draft" },
    ]);
    const st4 = runStateCommand(st3.model, "addStateTransition", [
      { from: "Draft", to: "Published", label: "publish" },
    ]);
    const stReparsed = readStateProjectionModel(st4.source);
    expect(stReparsed?.transitions).toHaveLength(2);

    // Class: blank -> 2 classes + member -> UML inheritance relation
    const cl0 = readClassProjectionModel("classDiagram\n");
    expect(cl0?.nodes).toHaveLength(0);
    const cl1 = runClassCommand(cl0!, "addClass", [
      { id: "Repository", annotation: "interface" },
    ]);
    const cl2 = runClassCommand(cl1.model, "addClass", [
      { id: "SqlRepository" },
    ]);
    const cl3 = runClassCommand(cl2.model, "addClassMember", [
      cl2.selection!,
      {
        kind: "operation",
        visibility: "+",
        name: "findById",
        parameters: "id: string",
        returnType: "Doc",
      },
    ]);
    const cl4 = runClassCommand(cl3.model, "connectClasses", [
      {
        fromSourceId: "SqlRepository",
        toSourceId: "Repository",
        kind: "..|>",
        label: "implements",
      },
    ]);
    const clReparsed = readClassProjectionModel(cl4.source);
    expect(clReparsed?.nodes).toHaveLength(2);
    expect(clReparsed?.relations).toHaveLength(1);
    expect(clReparsed?.relations[0]?.label).toBe("implements");
  });
});
