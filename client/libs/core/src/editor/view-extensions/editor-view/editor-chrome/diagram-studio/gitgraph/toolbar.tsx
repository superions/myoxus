// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  AddTagIcon,
  ArrowRightBigIcon,
  CheckIcon,
  ChevronDownIcon,
  CircleIcon,
  DeleteIcon,
  DualLinkIcon,
  EditIcon,
  GitBranchIcon,
  StarIcon,
} from "@myoxus/icons/react";
import { useLiveData } from "@myoxus/infra";
import {
  Badge,
  Button,
  Divider,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MyoxusText,
  MyoxusTextInput,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
} from "@myoxus/ui-facade";
import type {
  MermaidGitDirection,
  MermaidGitSourceCommitType,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { blurTarget, DiagramStudioShell, keepEditorFocus } from "../shell";
import { GitGraphStudioController } from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

export interface GitGraphStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

const COMMIT_TYPES: readonly {
  readonly id: MermaidGitSourceCommitType;
  readonly label: string;
}[] = [
  { id: "NORMAL", label: "Normal" },
  { id: "HIGHLIGHT", label: "Highlight" },
  { id: "REVERSE", label: "Reverse" },
];

const DIRECTIONS: readonly MermaidGitDirection[] = ["LR", "TB", "BT"];

export function GitGraphStudioToolbar({
  editor,
  doc,
  readonly = false,
}: GitGraphStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(
    () => new GitGraphStudioController(editor),
    [editor],
  );
  useEffect(() => () => controller.dispose(), [controller]);
  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );
  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const [branchOpen, setBranchOpen] = useState(false);
  const [branchDraft, setBranchDraft] = useState("");

  const [mergeOpen, setMergeOpen] = useState(false);
  const [mergeSourceKey, setMergeSourceKey] = useState("");
  const [mergeIdDraft, setMergeIdDraft] = useState("");
  const [mergeTagDraft, setMergeTagDraft] = useState("");

  const [cherryOpen, setCherryOpen] = useState(false);
  const [cherryCommitKey, setCherryCommitKey] = useState("");
  const [cherryTagDraft, setCherryTagDraft] = useState("");

  const [commitEditOpen, setCommitEditOpen] = useState(false);
  const [commitIdDraft, setCommitIdDraft] = useState("");
  const [commitMsgDraft, setCommitMsgDraft] = useState("");
  const [commitTagDraft, setCommitTagDraft] = useState("");

  const [branchRenameOpen, setBranchRenameOpen] = useState(false);
  const [branchRenameDraft, setBranchRenameDraft] = useState("");
  const [sourceOpen, setSourceOpen] = useState(false);

  const selectionIdentity =
    state.selectedCommit?.sourceKey ??
    state.selectedBranch?.sourceKey ??
    state.selectedStatementKey ??
    `count:${state.selectedCount}`;

  useEffect(() => {
    setCommitEditOpen(false);
    setBranchRenameOpen(false);
  }, [selectionIdentity]);

  const closePopovers = () => {
    setBranchOpen(false);
    setMergeOpen(false);
    setCherryOpen(false);
    setCommitEditOpen(false);
    setBranchRenameOpen(false);
    setSourceOpen(false);
  };

  const openBranchPopover = () => {
    const used = new Set(state.branches.map((b) => b.name));
    let idx = 1;
    let candidate = "feature";
    while (used.has(candidate)) {
      idx += 1;
      candidate = `feature-${idx}`;
    }
    setBranchDraft(candidate);
    setBranchOpen(true);
  };

  const openMergePopover = () => {
    const target = state.mergeableBranches[0];
    setMergeSourceKey(target?.sourceKey ?? "");
    setMergeIdDraft("");
    setMergeTagDraft("");
    setMergeOpen(true);
  };

  const openCherryPopover = () => {
    const target = state.cherryPickableCommits[0];
    setCherryCommitKey(target?.sourceKey ?? "");
    setCherryTagDraft("");
    setCherryOpen(true);
  };

  const checkoutTargets = state.branches.filter(
    (b) => !b.isActive && Boolean(b.sourceKey),
  );

  const primaryTools = (
    <>
      <Button
        variant="plain"
        size="default"
        prefix={<CircleIcon />}
        data-testid="gitgraph-ribbon-commit"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          closePopovers();
          controller.addCommit();
        }}
      >
        {t["com.myoxus.editor.mermaid.git-graph-commit"]()}
      </Button>

      <Popover
        opened={branchOpen}
        onChange={setBranchOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={branchOpen ? "secondary" : "plain"}
            size="default"
            prefix={<GitBranchIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="gitgraph-ribbon-branch"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !branchOpen;
              closePopovers();
              if (next) openBranchPopover();
            }}
          >
            {t["com.myoxus.editor.mermaid.sequence-branch"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.compact}
            data-testid="gitgraph-branch-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.editor.mermaid.sequence-branch"]()}
            </MyoxusText>
            <MyoxusTextInput
              value={branchDraft}
              onChange={setBranchDraft}
              placeholder="feature"
              data-testid="gitgraph-branch-name-input"
              onKeyDown={(event) => {
                if (event.key === "Enter" && branchDraft.trim()) {
                  controller.createBranch(branchDraft);
                  setBranchOpen(false);
                }
              }}
            />
            <Group justify="flex-end">
              <Button
                variant="primary"
                size="small"
                disabled={!branchDraft.trim()}
                data-testid="gitgraph-branch-apply"
                onClick={() => {
                  controller.createBranch(branchDraft);
                  setBranchOpen(false);
                }}
              >
                {t["com.myoxus.editor.mermaid.architecture-apply"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

      <Menu
        contentOptions={{ align: "start" }}
        items={checkoutTargets.map((branch) => (
          <MenuItem
            key={branch.sourceKey}
            data-testid={`gitgraph-checkout-${branch.name}`}
            onClick={() => controller.checkoutBranch(branch.sourceKey)}
          >
            {branch.name}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="default"
          prefix={<ArrowRightBigIcon />}
          suffix={<ChevronDownIcon />}
          disabled={checkoutTargets.length === 0}
          data-testid="gitgraph-ribbon-checkout"
          onMouseDown={keepEditorFocus}
        >
          {t["com.myoxus.editor.mermaid.git-graph-checkout"]()}
        </Button>
      </Menu>

      <Divider orientation="vertical" />

      <Popover
        opened={mergeOpen}
        onChange={setMergeOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={mergeOpen ? "secondary" : "plain"}
            size="default"
            prefix={<DualLinkIcon />}
            suffix={<ChevronDownIcon />}
            disabled={state.mergeableBranches.length === 0}
            data-testid="gitgraph-ribbon-merge"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !mergeOpen;
              closePopovers();
              if (next) openMergePopover();
            }}
          >
            {t["com.myoxus.editor.mermaid.git-graph-merge"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.smPlus}
            data-testid="gitgraph-merge-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {`${t["com.myoxus.editor.mermaid.git-graph-merge"]()} → ${state.activeBranchName}`}
            </MyoxusText>
            <Menu
              noPortal
              contentOptions={{ align: "start" }}
              items={state.mergeableBranches.map((branch) => (
                <MenuItem
                  key={branch.sourceKey}
                  suffixIcon={
                    mergeSourceKey === branch.sourceKey ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  onClick={() => setMergeSourceKey(branch.sourceKey)}
                >
                  {branch.name}
                </MenuItem>
              ))}
            >
              <Button
                block
                justifyContent="space-between"
                variant="secondary"
                size="small"
                prefix={<GitBranchIcon />}
                suffix={<ChevronDownIcon />}
                data-testid="gitgraph-merge-branch-select"
              >
                {state.mergeableBranches.find(
                  (b) => b.sourceKey === mergeSourceKey,
                )?.name ?? mergeSourceKey}
              </Button>
            </Menu>
            <MyoxusTextInput
              value={mergeIdDraft}
              onChange={setMergeIdDraft}
              placeholder="Merge ID (optional)"
              data-testid="gitgraph-merge-id-input"
              onKeyDown={(event) => {
                if (event.key === "Enter" && mergeSourceKey) {
                  controller.mergeBranch(mergeSourceKey, {
                    id: mergeIdDraft,
                    tag: mergeTagDraft,
                  });
                  setMergeOpen(false);
                }
              }}
            />
            <MyoxusTextInput
              value={mergeTagDraft}
              onChange={setMergeTagDraft}
              placeholder="Tag (optional, e.g. v1.0)"
              data-testid="gitgraph-merge-tag-input"
              onKeyDown={(event) => {
                if (event.key === "Enter" && mergeSourceKey) {
                  controller.mergeBranch(mergeSourceKey, {
                    id: mergeIdDraft,
                    tag: mergeTagDraft,
                  });
                  setMergeOpen(false);
                }
              }}
            />
            <Group justify="flex-end">
              <Button
                variant="primary"
                size="small"
                disabled={!mergeSourceKey}
                data-testid="gitgraph-merge-apply"
                onClick={() => {
                  if (!mergeSourceKey) return;
                  controller.mergeBranch(mergeSourceKey, {
                    id: mergeIdDraft,
                    tag: mergeTagDraft,
                  });
                  setMergeOpen(false);
                }}
              >
                {t["com.myoxus.editor.mermaid.architecture-apply"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

      <Popover
        opened={cherryOpen}
        onChange={setCherryOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={cherryOpen ? "secondary" : "plain"}
            size="default"
            prefix={<StarIcon />}
            suffix={<ChevronDownIcon />}
            disabled={state.cherryPickableCommits.length === 0}
            data-testid="gitgraph-ribbon-cherry-pick"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !cherryOpen;
              closePopovers();
              if (next) openCherryPopover();
            }}
          >
            {t["com.myoxus.editor.mermaid.git-graph-cherry-pick"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.smPlus}
            data-testid="gitgraph-cherry-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.editor.mermaid.git-graph-cherry-pick"]()}
            </MyoxusText>
            <Menu
              noPortal
              contentOptions={{ align: "start" }}
              items={state.cherryPickableCommits.map((commit) => (
                <MenuItem
                  key={commit.sourceKey}
                  suffixIcon={
                    cherryCommitKey === commit.sourceKey ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  onClick={() => setCherryCommitKey(commit.sourceKey)}
                >
                  {`${commit.sourceId || commit.id} (${commit.branchName})`}
                </MenuItem>
              ))}
            >
              <Button
                block
                justifyContent="space-between"
                variant="secondary"
                size="small"
                prefix={<CircleIcon />}
                suffix={<ChevronDownIcon />}
                data-testid="gitgraph-cherry-commit-select"
              >
                <MyoxusText
                  component="span"
                  truncate
                  maw={DIAGRAM_LABEL_MAW.wide}
                >
                  {(() => {
                    const selected = state.cherryPickableCommits.find(
                      (c) => c.sourceKey === cherryCommitKey,
                    );
                    return selected
                      ? `${selected.sourceId || selected.id} (${selected.branchName})`
                      : cherryCommitKey;
                  })()}
                </MyoxusText>
              </Button>
            </Menu>
            <MyoxusTextInput
              value={cherryTagDraft}
              onChange={setCherryTagDraft}
              placeholder="Tag (optional)"
              data-testid="gitgraph-cherry-tag-input"
              onKeyDown={(event) => {
                if (event.key === "Enter" && cherryCommitKey) {
                  controller.cherryPickCommit(cherryCommitKey, cherryTagDraft);
                  setCherryOpen(false);
                }
              }}
            />
            <Group justify="flex-end">
              <Button
                variant="primary"
                size="small"
                disabled={!cherryCommitKey}
                data-testid="gitgraph-cherry-apply"
                onClick={() => {
                  if (!cherryCommitKey) return;
                  controller.cherryPickCommit(cherryCommitKey, cherryTagDraft);
                  setCherryOpen(false);
                }}
              >
                {t["com.myoxus.editor.mermaid.architecture-apply"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

      <Divider orientation="vertical" />

      <Menu
        contentOptions={{ align: "start" }}
        items={DIRECTIONS.map((dir) => (
          <MenuItem
            key={dir}
            data-testid={`gitgraph-direction-${dir}`}
            suffixIcon={state.direction === dir ? <CheckIcon /> : undefined}
            onClick={() => controller.setDirection(dir)}
          >
            {dir}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="default"
          suffix={<ChevronDownIcon />}
          data-testid="gitgraph-ribbon-direction"
          onMouseDown={keepEditorFocus}
        >
          {state.direction}
        </Button>
      </Menu>
    </>
  );

  const activeCommitType: MermaidGitSourceCommitType =
    state.selectedCommit?.customType ??
    (state.selectedCommit?.type === "HIGHLIGHT" ||
    state.selectedCommit?.type === "REVERSE"
      ? state.selectedCommit.type
      : "NORMAL");

  const secondaryTools = (
    <>
      <Badge tone="info" data-testid="gitgraph-active-branch-badge">
        {state.activeBranchName}
      </Badge>
      <Divider orientation="vertical" />

      {state.selectedCommit ? (
        <>
          <Popover
            opened={commitEditOpen}
            onChange={setCommitEditOpen}
            position="bottom-start"
            fitViewport
          >
            <PopoverTarget>
              <Button
                variant={commitEditOpen ? "secondary" : "plain"}
                size="small"
                prefix={<EditIcon />}
                data-testid="gitgraph-ribbon-edit-commit"
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  const next = !commitEditOpen;
                  closePopovers();
                  if (next && state.selectedCommit) {
                    setCommitIdDraft(state.selectedCommit.sourceId);
                    setCommitMsgDraft(state.selectedCommit.message);
                    setCommitTagDraft(state.selectedCommit.tags.join(", "));
                    setCommitEditOpen(true);
                  }
                }}
              >
                <MyoxusText
                  component="span"
                  truncate
                  maw={DIAGRAM_LABEL_MAW.lg}
                >
                  {state.selectedCommit.sourceId || state.selectedCommit.id}
                </MyoxusText>
              </Button>
            </PopoverTarget>
            <PopoverContent>
              {(() => {
                const submitCommitEdit = () => {
                  const tags = commitTagDraft
                    .split(",")
                    .map((item) => item.trim())
                    .filter(Boolean);
                  controller.editSelectedCommit({
                    id: commitIdDraft,
                    message: commitMsgDraft,
                    tags,
                  });
                  setCommitEditOpen(false);
                };
                return (
                  <Stack
                    gap="xs"
                    w={DIAGRAM_POPOVER_WIDTH.md}
                    data-testid="gitgraph-commit-edit-popover"
                  >
                    <MyoxusText tone="secondary" typographySlot="caption">
                      {t["com.myoxus.editor.mermaid.git-graph-commit"]()}
                    </MyoxusText>
                    {state.selectedCommit.kind !== "cherry-pick" && (
                      <MyoxusTextInput
                        value={commitIdDraft}
                        onChange={setCommitIdDraft}
                        placeholder="Commit ID"
                        data-testid="gitgraph-commit-id-input"
                        onKeyDown={(event) => {
                          if (event.key === "Enter") {
                            submitCommitEdit();
                          }
                        }}
                      />
                    )}
                    {state.selectedCommit.kind === "commit" && (
                      <MyoxusTextInput
                        value={commitMsgDraft}
                        onChange={setCommitMsgDraft}
                        placeholder="Message"
                        data-testid="gitgraph-commit-msg-input"
                        onKeyDown={(event) => {
                          if (event.key === "Enter") {
                            submitCommitEdit();
                          }
                        }}
                      />
                    )}
                    <MyoxusTextInput
                      value={commitTagDraft}
                      onChange={setCommitTagDraft}
                      placeholder="Tags (comma-separated, e.g. v1.0)"
                      data-testid="gitgraph-commit-tag-input"
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          submitCommitEdit();
                        }
                      }}
                    />
                    <Group justify="flex-end">
                      <Button
                        variant="primary"
                        size="small"
                        data-testid="gitgraph-commit-edit-apply"
                        onClick={submitCommitEdit}
                      >
                        {t["com.myoxus.editor.mermaid.architecture-apply"]()}
                      </Button>
                    </Group>
                  </Stack>
                );
              })()}
            </PopoverContent>
          </Popover>

          {state.selectedCommit.kind !== "cherry-pick" && (
            <Menu
              contentOptions={{ align: "start" }}
              items={COMMIT_TYPES.map((ct) => (
                <MenuItem
                  key={ct.id}
                  data-testid={`gitgraph-commit-type-${ct.id}`}
                  suffixIcon={
                    activeCommitType === ct.id ? <CheckIcon /> : undefined
                  }
                  onClick={() => controller.editSelectedCommit({ type: ct.id })}
                >
                  {ct.label}
                </MenuItem>
              ))}
            >
              <Button
                variant="plain"
                size="small"
                prefix={<AddTagIcon />}
                suffix={<ChevronDownIcon />}
                data-testid="gitgraph-ribbon-commit-type"
                onMouseDown={keepEditorFocus}
              >
                {COMMIT_TYPES.find((ct) => ct.id === activeCommitType)?.label ??
                  activeCommitType}
              </Button>
            </Menu>
          )}

          <IconButton
            variant="plain"
            size="small"
            aria-label={t["Delete"]()}
            tooltip={t["Delete"]()}
            tooltipOptions={{ side: "bottom" }}
            data-testid="gitgraph-ribbon-delete"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              controller.deleteSelection();
            }}
          >
            <DeleteIcon />
          </IconButton>
        </>
      ) : state.selectedBranch ? (
        <>
          <Popover
            opened={branchRenameOpen}
            onChange={setBranchRenameOpen}
            position="bottom-start"
            fitViewport
          >
            <PopoverTarget>
              <Button
                variant={branchRenameOpen ? "secondary" : "plain"}
                size="small"
                prefix={<EditIcon />}
                data-testid="gitgraph-ribbon-rename-branch"
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  const next = !branchRenameOpen;
                  closePopovers();
                  if (next && state.selectedBranch) {
                    setBranchRenameDraft(state.selectedBranch.name);
                    setBranchRenameOpen(true);
                  }
                }}
              >
                <MyoxusText
                  component="span"
                  truncate
                  maw={DIAGRAM_LABEL_MAW.lg}
                >
                  {state.selectedBranch.name}
                </MyoxusText>
              </Button>
            </PopoverTarget>
            <PopoverContent>
              <Stack
                gap="xs"
                w={DIAGRAM_POPOVER_WIDTH.compact}
                data-testid="gitgraph-branch-rename-popover"
              >
                <MyoxusText tone="secondary" typographySlot="caption">
                  {t["Rename"]()}
                </MyoxusText>
                <MyoxusTextInput
                  value={branchRenameDraft}
                  onChange={setBranchRenameDraft}
                  data-testid="gitgraph-branch-rename-input"
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && branchRenameDraft.trim()) {
                      controller.renameSelectedBranch(branchRenameDraft);
                      setBranchRenameOpen(false);
                    }
                  }}
                />
                <Group justify="flex-end">
                  <Button
                    variant="primary"
                    size="small"
                    disabled={!branchRenameDraft.trim()}
                    data-testid="gitgraph-branch-rename-apply"
                    onClick={() => {
                      controller.renameSelectedBranch(branchRenameDraft);
                      setBranchRenameOpen(false);
                    }}
                  >
                    {t["com.myoxus.editor.mermaid.architecture-apply"]()}
                  </Button>
                </Group>
              </Stack>
            </PopoverContent>
          </Popover>

          {!state.selectedBranch.isActive && state.selectedBranch.sourceKey && (
            <Button
              variant="plain"
              size="small"
              prefix={<ArrowRightBigIcon />}
              data-testid="gitgraph-ribbon-checkout-selected"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                controller.checkoutBranch(state.selectedBranch!.sourceKey);
              }}
            >
              {t["com.myoxus.editor.mermaid.git-graph-checkout"]()}
            </Button>
          )}

          <IconButton
            variant="plain"
            size="small"
            disabled={state.selectedBranch.isMain}
            aria-label={t["Delete"]()}
            tooltip={t["Delete"]()}
            tooltipOptions={{ side: "bottom" }}
            data-testid="gitgraph-ribbon-delete"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              controller.deleteSelection();
            }}
          >
            <DeleteIcon />
          </IconButton>
        </>
      ) : (
        <>
          <Button variant="plain" size="small" disabled prefix={<EditIcon />}>
            {t["com.myoxus.editor.mermaid.git-graph-commit"]()}
          </Button>
          <Button
            variant="plain"
            size="small"
            disabled
            prefix={<GitBranchIcon />}
          >
            {t["com.myoxus.editor.mermaid.sequence-branch"]()}
          </Button>
          <IconButton
            variant="plain"
            size="small"
            disabled={!state.selectedStatementKey}
            aria-label={t["Delete"]()}
            data-testid="gitgraph-ribbon-delete"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              controller.deleteSelection();
            }}
          >
            <DeleteIcon />
          </IconButton>
        </>
      )}
    </>
  );

  return (
    <DiagramStudioShell
      ariaLabel={t["com.myoxus.diagram.studio.gitgraph.label"]()}
      toolbarTestId="gitgraph-studio-toolbar"
      testIdPrefix="gitgraph"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="gitGraph"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "git-graph")}
      onExportSvg={() => void controller.exportSvg(docTitle || "git-graph")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={state.commits.length === 0 && state.branches.length <= 1}
      blankHint={t["com.myoxus.diagram.studio.gitgraph.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
