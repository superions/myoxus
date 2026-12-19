// @vitest-environment happy-dom
// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { readFileSync } from "node:fs";
import path from "node:path";
import {
  addMermaidArchitectureEdge,
  addMermaidArchitectureService,
  addMindmapNode,
  addRequirementObject,
  addRequirementRelation,
  generateMermaidArchitectureSource,
  parseMermaidArchitectureSource,
  parseMermaidSequenceSource,
  readBlockProjectionModel,
  readC4ProjectionModel,
  readClassProjectionModel,
  readErProjectionModel,
  readGitGraphProjectionModel,
  readMindmapProjectionModel,
  readRequirementProjectionModel,
  readSequenceProjectionModel,
  readStateProjectionModel,
  runBlockCommand,
  runC4Command,
  runClassCommand,
  runErCommand,
  runGitGraphCommand,
  runSequenceCommand,
  runStateCommand,
} from "@virgultum/block-mermaid";
import { describe, expect, test } from "vitest";
import { ArchitectureStudioController } from "./architecture/controller";
import { BlockStudioController } from "./block/controller";
import { C4StudioController } from "./c4/controller";
import { ClassStudioController } from "./class/controller";
import { ErStudioController } from "./er/controller";
import { GitGraphStudioController } from "./gitgraph/controller";
import { MindmapStudioController } from "./mindmap/controller";
import { RequirementStudioController } from "./requirement/controller";
import { SequenceStudioController } from "./sequence/controller";
import { StateStudioController } from "./state/controller";
import {
  ENABLED_DIAGRAM_STUDIO_FAMILIES,
  isDiagramStudioMeta,
  isFlowchartStudioMeta,
  resolveDiagramStudioFamily,
} from "./studio-meta";

describe("diagram studio metadata resolution and Wave 1 contracts", () => {
  test("resolves all 11 target Mermaid studio families across catalog IDs and Mermaid parser aliases", () => {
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
      ["requirement", "requirement"],
      ["requirementDiagram", "requirement"],
      ["block", "block"],
      ["block-beta", "block"],
      ["git-graph", "gitgraph"],
      ["gitGraph", "gitgraph"],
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

  test("activates studio chrome for Flowchart and all Wave 1, Wave 2, and Wave 3 families", () => {
    for (const family of [
      "flowchart",
      "sequence",
      "architecture",
      "c4",
      "er",
      "mindmap",
      "state",
      "class",
      "requirement",
      "block",
      "gitgraph",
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

    const req = new RequirementStudioController(null);
    expect(req.getSnapshot().hasOwner).toBe(false);
    expect(req.getSnapshot().direction).toBe("TB");
    expect(req.getSnapshot().objects).toEqual([]);
    req.dispose();

    const blk = new BlockStudioController(null);
    expect(blk.getSnapshot().hasOwner).toBe(false);
    expect(blk.getSnapshot().columns).toBe(3);
    expect(blk.getSnapshot().nodes).toEqual([]);
    blk.dispose();

    const git = new GitGraphStudioController(null);
    expect(git.getSnapshot().hasOwner).toBe(false);
    expect(git.getSnapshot().direction).toBe("LR");
    expect(git.getSnapshot().commits).toEqual([]);
    git.dispose();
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

    // Requirement: blank -> functionalRequirement + element -> satisfies relation
    const req0 = readRequirementProjectionModel("requirementDiagram\n");
    expect(req0?.requirements).toHaveLength(0);
    const req1 = addRequirementObject(
      req0!,
      "functionalRequirement",
      "user_auth",
    );
    expect(req1.changed).toBe(true);
    const req2 = addRequirementObject(req1.model, "element", "auth_service");
    const reqKey = req2.model.requirements[0]!.sourceKey!;
    const elKey = req2.model.elements[0]!.sourceKey!;
    const req3 = addRequirementRelation(req2.model, {
      sourceKey: elKey,
      targetKey: reqKey,
      kind: "satisfies",
      sourceForm: "right",
    });
    const reqReparsed = readRequirementProjectionModel(req3.source);
    expect(reqReparsed?.requirements).toHaveLength(1);
    expect(reqReparsed?.elements).toHaveLength(1);
    expect(reqReparsed?.relations).toHaveLength(1);

    // Block: blank -> 2 blocks -> connection
    const blk0 = readBlockProjectionModel("block-beta\n  columns 3\n");
    expect(blk0?.nodes).toHaveLength(0);
    const blk1 = runBlockCommand(blk0!, "addBlock", [
      { id: "Ingest", label: "Ingest", syntax: "stadium" },
    ]);
    const blk2 = runBlockCommand(blk1.model, "addBlock", [
      { id: "Store", label: "Store", syntax: "cylinder" },
    ]);
    const blk3 = runBlockCommand(blk2.model, "addBlockConnection", [
      { from: "Ingest", to: "Store", token: "-->", label: "writes" },
    ]);
    const blkReparsed = readBlockProjectionModel(blk3.source);
    expect(blkReparsed?.nodes).toHaveLength(2);
    expect(blkReparsed?.edges).toHaveLength(1);

    // Git Graph: blank -> commit -> branch -> commit -> checkout main -> merge
    const git0 = readGitGraphProjectionModel("gitGraph\n");
    expect(git0?.derivedGraph?.occurrences).toHaveLength(0);
    const git1 = runGitGraphCommand(git0!, "addGitGraphCommit", [
      { sourceKey: null, position: "after" },
      { id: "Init", message: "", type: "NORMAL", tags: ["v1.0"] },
    ]);
    const git2 = runGitGraphCommand(git1.model, "createGitGraphBranch", [
      { sourceKey: null, position: "after" },
      "feature",
      null,
      true,
    ]);
    const git3 = runGitGraphCommand(git2.model, "addGitGraphCommit", [
      { sourceKey: null, position: "after" },
      { id: "Feat", message: "", type: "HIGHLIGHT", tags: [] },
    ]);
    const mainBranchKey = git3.model.branches[0]!.sourceKey!;
    const featureBranchKey = git3.model.branches[1]!.sourceKey!;
    const git4 = runGitGraphCommand(git3.model, "createGitGraphCheckout", [
      { sourceKey: null, position: "after" },
      { sourceKey: mainBranchKey },
    ]);
    const git5 = runGitGraphCommand(git4.model, "createGitGraphMerge", [
      { sourceKey: null, position: "after" },
      { sourceKey: featureBranchKey },
      { id: "Release", type: null, tags: ["v1.1"] },
    ]);
    const gitReparsed = readGitGraphProjectionModel(git5.source);
    expect(gitReparsed?.branches).toHaveLength(2);
    expect(gitReparsed?.derivedGraph?.occurrences).toHaveLength(3);
  });

  test("shipped managed Wave 3 showcase templates parse cleanly into valid domain models", () => {
    const templatesDir = path.resolve(
      __dirname,
      "../../../../../../../../..",
      "server/templates/diagrams/src/myoxus-mermaid-templates/templates",
    );
    const readTemplate = (filename: string) =>
      readFileSync(path.join(templatesDir, filename), "utf8");

    const reqModel = readRequirementProjectionModel(
      readTemplate("requirement-auth-compliance.mmd"),
    );
    expect(reqModel?.requirements.length).toBeGreaterThanOrEqual(2);
    expect(reqModel?.elements.length).toBeGreaterThanOrEqual(2);
    expect(reqModel?.relations.length).toBeGreaterThanOrEqual(3);

    const blockModel = readBlockProjectionModel(
      readTemplate("block-data-pipeline.mmd"),
    );
    expect(blockModel?.nodes.length).toBeGreaterThanOrEqual(4);
    expect(blockModel?.groups.length).toBeGreaterThanOrEqual(1);
    expect(blockModel?.edges.length).toBeGreaterThanOrEqual(3);

    const gitModel = readGitGraphProjectionModel(
      readTemplate("gitgraph-feature-release.mmd"),
    );
    expect(gitModel?.branches.length).toBeGreaterThanOrEqual(3);
    expect(gitModel?.derivedGraph?.occurrences.length).toBeGreaterThanOrEqual(
      6,
    );
  });
});
