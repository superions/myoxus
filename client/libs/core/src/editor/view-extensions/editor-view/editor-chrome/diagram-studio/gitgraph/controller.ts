// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  getMermaidBlockSource,
  gitGraphBinding,
  gitGraphModelToVisual,
  nextGitGraphExplicitCommitId,
  orderedGitGraphBranches,
  readGitGraphProjectionModel,
  runGitGraphCommand,
  type GitGraphCommandArgs,
  type GitGraphCommandName,
  type MermaidGitDirection,
  type MermaidGitGraphModel,
  type MermaidGitSourceCommitType,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type GitGraphBranchSummary = {
  readonly id: string;
  readonly name: string;
  readonly sourceKey: string;
  readonly isMain: boolean;
  readonly isActive: boolean;
  readonly hasHead: boolean;
  readonly headSourceKey: string | null;
  readonly declaredOrder: number | null;
};

export type GitGraphCommitSummary = {
  readonly sourceKey: string;
  readonly id: string;
  readonly sourceId: string;
  readonly message: string;
  readonly branchId: string;
  readonly branchName: string;
  readonly kind: "commit" | "merge" | "cherry-pick";
  readonly type: "NORMAL" | "HIGHLIGHT" | "REVERSE" | "MERGE" | "CHERRY_PICK";
  readonly customType: MermaidGitSourceCommitType | null;
  readonly tags: readonly string[];
};

export type GitGraphStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly direction: MermaidGitDirection;
  readonly activeBranchId: string;
  readonly activeBranchName: string;
  readonly activeBranchHasHead: boolean;
  readonly branches: readonly GitGraphBranchSummary[];
  readonly commits: readonly GitGraphCommitSummary[];
  readonly mergeableBranches: readonly GitGraphBranchSummary[];
  readonly cherryPickableCommits: readonly GitGraphCommitSummary[];
  readonly selectedCommit: GitGraphCommitSummary | null;
  readonly selectedBranch: GitGraphBranchSummary | null;
  readonly selectedStatementKey: string | null;
  readonly selectedCount: number;
};

const EMPTY_SNAPSHOT: GitGraphStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  direction: "LR",
  activeBranchId: "main",
  activeBranchName: "main",
  activeBranchHasHead: false,
  branches: [],
  commits: [],
  mergeableBranches: [],
  cherryPickableCommits: [],
  selectedCommit: null,
  selectedBranch: null,
  selectedStatementKey: null,
  selectedCount: 0,
};

const EOF_ANCHOR = { sourceKey: null, position: "after" } as const;

/**
 * Mermaid `gitGraph` requires an explicit immediate `parent:` reference when
 * cherry-picking a merge commit (`gitgraph.cherry.merge-parent`). Resolve a
 * valid referenceable (or promotable) immediate parent occurrence key.
 */
export function resolveGitGraphMergeCherryParentKey(
  model: MermaidGitGraphModel,
  commitSourceKey: string,
): string | null {
  const derived = model.derivedGraph;
  if (!derived) return null;
  const occurrence = derived.occurrences.find(
    (item) => item.sourceKey === commitSourceKey,
  );
  if (!occurrence || occurrence.kind !== "merge") return null;
  const commitIds = derived.finalContext.commitIds;
  for (const ref of occurrence.parentReferences) {
    const candidateKey = commitIds.get(ref);
    if (!candidateKey) continue;
    const candidate = derived.occurrences.find(
      (item) => item.sourceKey === candidateKey,
    );
    if (
      candidate &&
      (candidate.referenceable || candidate.kind !== "cherry-pick")
    ) {
      return candidate.sourceKey;
    }
  }
  return null;
}

export class GitGraphStudioController extends DiagramStudioBaseController<GitGraphStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected matchesDiagramType(diagramType: string | undefined): boolean {
    return diagramType === "gitGraph";
  }

  protected defaultStarterSource(): string {
    return "gitGraph\n";
  }

  protected defaultOwnerTitle(): string {
    return "Git Graph";
  }

  private readDomainModel(
    owner = this.findOwner(),
  ): MermaidGitGraphModel | null {
    if (!owner) return null;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner) ?? undefined;
    return readGitGraphProjectionModel(source, visual);
  }

  protected computeSnapshot(): GitGraphStudioSnapshot {
    if (!this.host) return EMPTY_SNAPSHOT;
    const owner = this.findOwner();
    const gfx = this.gfx;
    const activeTool =
      gfx?.tool.currentToolName$.value === "pan" ? "pan" : "default";
    if (!owner) {
      return {
        ...EMPTY_SNAPSHOT,
        canUndo: this.host.store.canUndo,
        canRedo: this.host.store.canRedo,
        activeTool,
      };
    }

    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const domain = readGitGraphProjectionModel(source, visual ?? undefined);
    const { nodeIds } = this.getSelectionIdentities();

    const finalCtx = domain?.derivedGraph?.finalContext;
    const activeBranchId = finalCtx?.branch ?? domain?.mainBranchId ?? "main";
    const activeHeadKey = finalCtx?.branchHeads.get(activeBranchId) ?? null;

    const orderedBranches = domain ? orderedGitGraphBranches(domain) : [];
    const branchNameById = new Map(orderedBranches.map((b) => [b.id, b.name]));

    const branches: GitGraphBranchSummary[] = orderedBranches.map((b) => {
      const headKey = finalCtx?.branchHeads.get(b.id) ?? null;
      return {
        id: b.id,
        name: b.name,
        sourceKey: b.sourceKey ?? "",
        isMain: b.id === domain?.mainBranchId,
        isActive: b.id === activeBranchId,
        hasHead: Boolean(headKey),
        headSourceKey: headKey,
        declaredOrder: b.declaredOrder,
      };
    });

    const activeBranchName =
      branchNameById.get(activeBranchId) ?? domain?.mainBranchName ?? "main";

    const occurrences = domain?.derivedGraph?.occurrences ?? [];
    const commits: GitGraphCommitSummary[] = occurrences
      .filter((c) => !c.shadowed)
      .map((c) => ({
        sourceKey: c.sourceKey,
        id: c.id,
        sourceId: c.sourceId,
        message: c.kind === "commit" ? c.message : "",
        branchId: c.branchId,
        branchName: branchNameById.get(c.branchId) ?? c.branchId,
        kind: c.kind,
        type: c.type,
        customType: c.customType,
        tags: c.tags,
      }));

    const mergeableBranches = activeHeadKey
      ? branches.filter(
          (b) =>
            !b.isActive &&
            b.hasHead &&
            b.headSourceKey !== activeHeadKey &&
            Boolean(b.sourceKey),
        )
      : [];

    const cherryPickableCommits = activeHeadKey
      ? commits.filter(
          (c) =>
            c.branchId !== activeBranchId &&
            c.kind !== "cherry-pick" &&
            (c.kind !== "merge" ||
              (domain !== null &&
                resolveGitGraphMergeCherryParentKey(domain, c.sourceKey) !==
                  null)),
        )
      : [];

    // Resolve single-item selection through GFX binding so clicking any commit
    // carrier (dot, ID caption, message, tag) or branch carrier (pill, origin,
    // head) smoothly populates Row 2.
    let selectedCommit: GitGraphCommitSummary | null = null;
    let selectedBranch: GitGraphBranchSummary | null = null;
    let selectedStatementKey: string | null = null;

    if (nodeIds.length === 1 && visual) {
      const selectedVisualNode = visual.nodes.find((n) => n.id === nodeIds[0]);
      const binding = selectedVisualNode
        ? gitGraphBinding(selectedVisualNode)
        : null;
      if (binding) {
        if (
          binding.role === "commit" ||
          binding.role === "id" ||
          binding.role === "message" ||
          binding.role === "tag"
        ) {
          selectedCommit =
            commits.find((c) => c.sourceKey === binding.sourceKey) ?? null;
        } else if (binding.role === "branch") {
          selectedBranch =
            branches.find(
              (b) =>
                b.sourceKey === binding.sourceKey ||
                (binding.branch && b.id === binding.branch),
            ) ?? null;
        } else if (binding.role === "statement") {
          selectedStatementKey = binding.sourceKey;
        }
      }
    }

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: commits.length,
      edgeCount: visual?.edges.length ?? 0,
      subgraphCount: 0,
      canUndo: this.host.store.canUndo,
      canRedo: this.host.store.canRedo,
      activeTool,
      direction: domain?.direction ?? "LR",
      activeBranchId,
      activeBranchName,
      activeBranchHasHead: Boolean(activeHeadKey),
      branches,
      commits,
      mergeableBranches,
      cherryPickableCommits,
      selectedCommit,
      selectedBranch,
      selectedStatementKey,
      selectedCount:
        selectedCommit || selectedBranch || selectedStatementKey
          ? 1
          : nodeIds.length,
    };
  }

  private commitCommand<K extends GitGraphCommandName>(
    owner: NonNullable<ReturnType<GitGraphStudioController["findOwner"]>>,
    name: K,
    args: GitGraphCommandArgs<K>,
    selectTarget?: "commit" | "branch",
  ): boolean {
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const wasBlank =
      (model.derivedGraph?.occurrences.length ?? 0) === 0 &&
      model.branches.length <= 1;
    const res = runGitGraphCommand(model, name, args);
    if (res.status === "rejected" || !res.changed) return false;

    const nextVisual = gitGraphModelToVisual(res.model);
    const applied = this.applySourceMutation(owner, res.source, {
      visualModel: nextVisual,
      fitWhenPopulated: wasBlank,
    });
    if (!applied.ok) return false;

    if (res.selection && selectTarget) {
      const targetNodeId =
        selectTarget === "branch" ? `${res.selection}:branch` : res.selection;
      this.selectGfxNode(owner, targetNodeId);
      this.refresh();
    }
    return true;
  }

  addCommit(options?: {
    readonly id?: string;
    readonly message?: string;
    readonly type?: MermaidGitSourceCommitType;
    readonly tag?: string;
  }): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const id = options?.id?.trim() || nextGitGraphExplicitCommitId(model);
    const tags = options?.tag?.trim() ? [options.tag.trim()] : [];
    return this.commitCommand(
      owner,
      "addGitGraphCommit",
      [
        EOF_ANCHOR,
        {
          id,
          message: options?.message?.trim() ?? "",
          type: options?.type ?? "NORMAL",
          tags,
        },
      ],
      "commit",
    );
  }

  createBranch(name: string): boolean {
    const owner = this.ensureOwner();
    const trimmed = name.trim();
    if (!owner || !trimmed) return false;
    return this.commitCommand(
      owner,
      "createGitGraphBranch",
      [EOF_ANCHOR, trimmed, null, true],
      "branch",
    );
  }

  checkoutBranch(branchSourceKey: string): boolean {
    const owner = this.ensureOwner();
    if (!owner || !branchSourceKey) return false;
    return this.commitCommand(owner, "createGitGraphCheckout", [
      EOF_ANCHOR,
      { sourceKey: branchSourceKey },
    ]);
  }

  mergeBranch(
    branchSourceKey: string,
    options?: {
      readonly id?: string;
      readonly type?: MermaidGitSourceCommitType | null;
      readonly tag?: string;
    },
  ): boolean {
    const owner = this.ensureOwner();
    if (!owner || !branchSourceKey) return false;
    const tags = options?.tag?.trim() ? [options.tag.trim()] : [];
    return this.commitCommand(
      owner,
      "createGitGraphMerge",
      [
        EOF_ANCHOR,
        { sourceKey: branchSourceKey },
        {
          id: options?.id?.trim() ?? "",
          type: options?.type ?? null,
          tags,
        },
      ],
      "commit",
    );
  }

  cherryPickCommit(commitSourceKey: string, tag?: string): boolean {
    const owner = this.ensureOwner();
    if (!owner || !commitSourceKey) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const parentKey = resolveGitGraphMergeCherryParentKey(
      model,
      commitSourceKey,
    );
    const tags = tag?.trim() ? [tag.trim()] : [];
    return this.commitCommand(
      owner,
      "cherryPickGitGraphOccurrence",
      [EOF_ANCHOR, commitSourceKey, parentKey, tags, true],
      "commit",
    );
  }

  setDirection(direction: MermaidGitDirection): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    return this.commitCommand(owner, "editGitGraphConfig", [{}, direction]);
  }

  editSelectedCommit(values: {
    readonly id?: string;
    readonly message?: string;
    readonly type?: MermaidGitSourceCommitType;
    readonly tags?: readonly string[];
  }): boolean {
    const owner = this.findOwner();
    const commit = this.snapshot.selectedCommit;
    if (!owner || !commit) return false;
    return this.commitCommand(
      owner,
      "editGitGraphCommit",
      [
        commit.sourceKey,
        {
          ...(values.id !== undefined && commit.kind !== "cherry-pick"
            ? { id: values.id.trim() || null }
            : {}),
          ...(values.message !== undefined && commit.kind === "commit"
            ? { message: values.message.trim() || null }
            : {}),
          ...(values.type !== undefined && commit.kind !== "cherry-pick"
            ? { type: values.type }
            : {}),
          ...(values.tags !== undefined ? { tags: values.tags } : {}),
        },
      ],
      "commit",
    );
  }

  renameSelectedBranch(name: string): boolean {
    const owner = this.findOwner();
    const branch = this.snapshot.selectedBranch;
    const trimmed = name.trim();
    if (!owner || !branch || !branch.sourceKey || !trimmed) return false;
    return this.commitCommand(
      owner,
      "editGitGraphBranch",
      [branch.sourceKey, { name: trimmed }],
      "branch",
    );
  }

  override deleteSelection(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const targetKey =
      this.snapshot.selectedCommit?.sourceKey ??
      (!this.snapshot.selectedBranch?.isMain
        ? this.snapshot.selectedBranch?.sourceKey
        : null) ??
      this.snapshot.selectedStatementKey;
    if (!targetKey) return false;
    return this.commitCommand(owner, "deleteGitGraphStatements", [
      [targetKey],
      "dependants",
    ]);
  }
}
