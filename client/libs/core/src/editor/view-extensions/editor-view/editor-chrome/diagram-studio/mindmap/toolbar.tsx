// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowDownBigIcon,
  ArrowUpBigIcon,
  CheckIcon,
  ChevronDownIcon,
  CircleIcon,
  CloudWorkspaceIcon,
  DeleteIcon,
  DuplicateIcon,
  EditIcon,
  GitBranchIcon,
  HexagonIcon,
  LayoutIcon,
  PlusIcon,
  RoundedRectangleIcon,
  SparklesIcon,
  SquareIcon,
} from "@myoxus/icons/react";
import { useLiveData } from "@myoxus/infra";
import {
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
} from "@myoxus/ui-facade";
import type { MermaidMindmapShape } from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import {
  blurTarget,
  DiagramStudioGalleryGrid,
  DiagramStudioShell,
  keepEditorFocus,
} from "../shell";
import { MindmapStudioController } from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

const MINDMAP_SHAPES: ReadonlyArray<{
  readonly id: MermaidMindmapShape;
  readonly labelKey:
    | "com.myoxus.editor.mermaid.option-default"
    | "com.myoxus.editor.mermaid.shape-rounded"
    | "com.myoxus.editor.mermaid.shape-square"
    | "com.myoxus.editor.mermaid.shape-circle"
    | "com.myoxus.editor.mermaid.shape-cloud"
    | "com.myoxus.editor.mermaid.shape-bang"
    | "com.myoxus.editor.mermaid.shape-hexagon";
}> = [
  { id: "default", labelKey: "com.myoxus.editor.mermaid.option-default" },
  { id: "rounded", labelKey: "com.myoxus.editor.mermaid.shape-rounded" },
  { id: "square", labelKey: "com.myoxus.editor.mermaid.shape-square" },
  { id: "circle", labelKey: "com.myoxus.editor.mermaid.shape-circle" },
  { id: "cloud", labelKey: "com.myoxus.editor.mermaid.shape-cloud" },
  { id: "bang", labelKey: "com.myoxus.editor.mermaid.shape-bang" },
  { id: "hexagon", labelKey: "com.myoxus.editor.mermaid.shape-hexagon" },
];

function mindmapShapeIcon(shape: MermaidMindmapShape) {
  switch (shape) {
    case "rounded":
      return <RoundedRectangleIcon />;
    case "square":
      return <SquareIcon />;
    case "circle":
      return <CircleIcon />;
    case "cloud":
      return <CloudWorkspaceIcon />;
    case "bang":
      return <SparklesIcon />;
    case "hexagon":
      return <HexagonIcon />;
    default:
      return <GitBranchIcon />;
  }
}

export interface MindmapStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

export function MindmapStudioToolbar({
  editor,
  doc,
  readonly = false,
}: MindmapStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(
    () => new MindmapStudioController(editor),
    [editor],
  );
  useEffect(() => () => controller.dispose(), [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  const [shapesOpen, setShapesOpen] = useState(false);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [labelOpen, setLabelOpen] = useState(false);
  const [labelDraft, setLabelDraft] = useState("");

  const closePopovers = useCallback(() => {
    setShapesOpen(false);
    setSourceOpen(false);
    setLabelOpen(false);
  }, []);

  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const selectionIdentity =
    state.selectedNode?.sourceKey ?? state.selectionKind;

  useEffect(() => {
    setLabelOpen(false);
  }, [selectionIdentity]);

  const shapeGalleryItems = useMemo(
    () =>
      MINDMAP_SHAPES.map((item) => ({
        id: item.id,
        label: t[item.labelKey](),
        icon: mindmapShapeIcon(item.id),
        active: state.selectedNode?.shape === item.id,
      })),
    [state.selectedNode?.shape, t],
  );

  const primaryTools = (
    <>
      {state.nodeCount === 0 ? (
        <Button
          variant="secondary"
          size="default"
          prefix={<PlusIcon />}
          data-testid="mindmap-ribbon-add-root"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            controller.addRoot("rounded");
          }}
        >
          {t["com.myoxus.diagram.studio.mindmap.add-root"]()}
        </Button>
      ) : (
        <>
          <Button
            variant="plain"
            size="default"
            prefix={<GitBranchIcon />}
            data-testid="mindmap-ribbon-add-child"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              controller.addChild();
            }}
          >
            {t["com.myoxus.editor.mermaid.add-child"]()}
          </Button>
          <Button
            variant="plain"
            size="default"
            prefix={<PlusIcon />}
            disabled={!state.selectedNode || state.selectedNode.isRoot}
            data-testid="mindmap-ribbon-add-sibling"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              controller.addSibling();
            }}
          >
            {t["com.myoxus.editor.mermaid.add-sibling"]()}
          </Button>
        </>
      )}

      <Popover
        opened={shapesOpen}
        onChange={setShapesOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={shapesOpen ? "secondary" : "plain"}
            size="default"
            prefix={mindmapShapeIcon(state.selectedNode?.shape ?? "rounded")}
            suffix={<ChevronDownIcon />}
            data-testid="mindmap-ribbon-shapes"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !shapesOpen;
              closePopovers();
              setShapesOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.mindmap.shape"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.mindmap.shape"]()}
            items={shapeGalleryItems}
            testIdPrefix="mindmap-shape-gallery"
            onPick={(id) => {
              controller.setSelectedShape(id as MermaidMindmapShape);
              setShapesOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Divider orientation="vertical" />

      <IconButton
        variant="plain"
        size="default"
        disabled={state.nodeCount === 0}
        aria-label={t["com.myoxus.editor.mermaid.mindmap-layout-balanced"]()}
        tooltip={t["com.myoxus.editor.mermaid.mindmap-layout-balanced"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="mindmap-ribbon-rebalance"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.rebalanceLayout();
        }}
      >
        <LayoutIcon />
      </IconButton>
    </>
  );

  const secondaryTools = state.selectedNode ? (
    <>
      <Popover
        opened={labelOpen}
        onChange={setLabelOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={labelOpen ? "secondary" : "plain"}
            size="small"
            prefix={<EditIcon />}
            data-testid="mindmap-ribbon-edit-label"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !labelOpen;
              closePopovers();
              setLabelDraft(state.selectedNode?.label ?? "");
              setLabelOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.xl}>
              {state.selectedNode.label}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Group gap="xs" w={DIAGRAM_POPOVER_WIDTH.compact} wrap="nowrap">
            <MyoxusTextInput
              value={labelDraft}
              onChange={setLabelDraft}
              placeholder="Topic"
              data-testid="mindmap-label-input"
              onKeyDown={(event) => {
                if (event.key === "Enter" && labelDraft.trim()) {
                  controller.renameSelected(labelDraft);
                  setLabelOpen(false);
                }
              }}
            />
            <Button
              variant="primary"
              size="small"
              disabled={!labelDraft.trim()}
              data-testid="mindmap-label-apply"
              onClick={() => {
                controller.renameSelected(labelDraft);
                setLabelOpen(false);
              }}
            >
              {t["com.myoxus.editor.mermaid.architecture-apply"]()}
            </Button>
          </Group>
        </PopoverContent>
      </Popover>

      <Menu
        contentOptions={{ align: "start" }}
        items={shapeGalleryItems.map((item) => (
          <MenuItem
            key={item.id}
            prefixIcon={item.icon}
            suffixIcon={item.active ? <CheckIcon /> : undefined}
            data-testid={`mindmap-node-shape-${item.id}`}
            onClick={() =>
              controller.setSelectedShape(item.id as MermaidMindmapShape)
            }
          >
            {item.label}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={mindmapShapeIcon(state.selectedNode.shape)}
          suffix={<ChevronDownIcon />}
          data-testid="mindmap-ribbon-node-shape"
          onMouseDown={keepEditorFocus}
        >
          {shapeGalleryItems.find((s) => s.id === state.selectedNode?.shape)
            ?.label ?? state.selectedNode.shape}
        </Button>
      </Menu>

      <Divider orientation="vertical" />

      <IconButton
        variant="plain"
        size="small"
        disabled={!state.selectedNode.canMoveUp}
        aria-label={t["com.myoxus.keyboardShortcuts.moveUp"]()}
        tooltip={t["com.myoxus.keyboardShortcuts.moveUp"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="mindmap-ribbon-move-up"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.moveSelectedSibling("up");
        }}
      >
        <ArrowUpBigIcon />
      </IconButton>
      <IconButton
        variant="plain"
        size="small"
        disabled={!state.selectedNode.canMoveDown}
        aria-label={t["com.myoxus.keyboardShortcuts.moveDown"]()}
        tooltip={t["com.myoxus.keyboardShortcuts.moveDown"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="mindmap-ribbon-move-down"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.moveSelectedSibling("down");
        }}
      >
        <ArrowDownBigIcon />
      </IconButton>

      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectedNode.isRoot}
        aria-label={t["com.myoxus.editor.keyboard.duplicate"]()}
        tooltip={t["com.myoxus.editor.keyboard.duplicate"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="mindmap-ribbon-duplicate"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.duplicateSelected();
        }}
      >
        <DuplicateIcon />
      </IconButton>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="mindmap-ribbon-delete"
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
        {t["Rename"]()}
      </Button>
      <Button
        variant="plain"
        size="small"
        disabled
        prefix={<RoundedRectangleIcon />}
      >
        {t["com.myoxus.diagram.studio.mindmap.shape"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectionKind === "none"}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="mindmap-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  );

  return (
    <DiagramStudioShell
      ariaLabel={t["com.myoxus.diagram.studio.mindmap.label"]()}
      toolbarTestId="mindmap-studio-toolbar"
      testIdPrefix="mindmap"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="mindmap"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "mindmap")}
      onExportSvg={() => void controller.exportSvg(docTitle || "mindmap")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={state.nodeCount === 0}
      blankHint={t["com.myoxus.diagram.studio.mindmap.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
