// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowDownBigIcon,
  ArrowRightBigIcon,
  ArrowUpBigIcon,
  BoldIcon,
  CheckIcon,
  ChevronDownIcon,
  DeleteIcon,
  DuplicateIcon,
  EditIcon,
  GroupIcon,
  ItalicIcon,
  LayoutIcon,
  LineStyleIcon,
  LinkIcon,
  MessageSquareTextIcon,
  MinusIcon,
  PlusIcon,
  WorkflowIcon,
} from "@myoxus/icons/react";
import { useLiveData } from "@myoxus/infra";
import {
  Button,
  ColorSwatch,
  Divider,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MenuScrollableSection,
  MenuSeparator,
  MyoxusText,
  MyoxusTextInput,
  Popover,
  PopoverContent,
  PopoverTarget,
  Scrollable,
  SimpleGrid,
  Stack,
  ToolbarQuickGroup,
} from "@myoxus/ui-facade";
import {
  mermaidShapeSyntaxLabel,
  type MermaidVisualDirection,
  type MermaidVisualEdgeLinkType,
  type MermaidVisualEdgeStyle,
  type MermaidVisualNodeShape,
  type MermaidVisualSemanticStyle,
} from "@virgultum/block-mermaid";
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
  DiagramStudioShell,
  keepEditorFocus,
} from "../diagram-studio/shell";
import { FlowchartAuthoringController } from "./controller";
import {
  FLOWCHART_FONT_SIZES,
  FLOWCHART_SEMANTIC_STYLES,
  FLOWCHART_SHAPE_GROUPS,
  flowchartShapeIcon,
  resolveFlowchartSemanticSwatch,
  type FlowchartShapeGroup,
  type FlowchartShapeGroupId,
} from "./shape-groups";
import {
  DIAGRAM_LABEL_MAW,
  DIAGRAM_POPOVER_WIDTH,
} from "../diagram-studio/popover-widths";

const FLOWCHART_DIRECTIONS: ReadonlyArray<{
  readonly value: MermaidVisualDirection;
  readonly labelKey:
    | "com.myoxus.flowchart.toolbar.direction-td"
    | "com.myoxus.flowchart.toolbar.direction-lr"
    | "com.myoxus.flowchart.toolbar.direction-bt"
    | "com.myoxus.flowchart.toolbar.direction-rl";
}> = [
  { value: "TD", labelKey: "com.myoxus.flowchart.toolbar.direction-td" },
  { value: "LR", labelKey: "com.myoxus.flowchart.toolbar.direction-lr" },
  { value: "BT", labelKey: "com.myoxus.flowchart.toolbar.direction-bt" },
  { value: "RL", labelKey: "com.myoxus.flowchart.toolbar.direction-rl" },
];

const EDGE_LINE_STYLES: ReadonlyArray<{
  readonly value: MermaidVisualEdgeStyle;
  readonly labelKey:
    | "com.myoxus.editor.mermaid.option-solid"
    | "com.myoxus.editor.mermaid.option-dotted"
    | "com.myoxus.editor.mermaid.option-thick";
}> = [
  { value: "solid", labelKey: "com.myoxus.editor.mermaid.option-solid" },
  { value: "dotted", labelKey: "com.myoxus.editor.mermaid.option-dotted" },
  { value: "thick", labelKey: "com.myoxus.editor.mermaid.option-thick" },
];

const EDGE_LINK_TYPES: ReadonlyArray<{
  readonly value: MermaidVisualEdgeLinkType;
  readonly labelKey:
    | "com.myoxus.editor.mermaid.option-arrow"
    | "com.myoxus.editor.mermaid.option-open"
    | "com.myoxus.editor.mermaid.option-bidirectional"
    | "com.myoxus.editor.mermaid.shape-circle"
    | "com.myoxus.editor.mermaid.option-cross";
}> = [
  { value: "arrow", labelKey: "com.myoxus.editor.mermaid.option-arrow" },
  { value: "open", labelKey: "com.myoxus.editor.mermaid.option-open" },
  {
    value: "bidirectional",
    labelKey: "com.myoxus.editor.mermaid.option-bidirectional",
  },
  { value: "circle", labelKey: "com.myoxus.editor.mermaid.shape-circle" },
  { value: "cross", labelKey: "com.myoxus.editor.mermaid.option-cross" },
];

function ShapeGalleryGrid({
  group,
  activeShape,
  onPick,
  testIdPrefix,
}: {
  readonly group: FlowchartShapeGroup;
  readonly activeShape?: MermaidVisualNodeShape;
  readonly onPick: (shape: MermaidVisualNodeShape) => void;
  readonly testIdPrefix: string;
}) {
  const t = useI18n();
  return (
    <Stack
      gap="xs"
      w={DIAGRAM_POPOVER_WIDTH.gallery}
      data-testid={`${testIdPrefix}-${group.id}`}
    >
      <MyoxusText
        component="span"
        tone="secondary"
        typographySlot="caption"
        fallbackSlot="body-small"
      >
        {t[group.titleKey]()}
      </MyoxusText>
      <SimpleGrid cols={2} spacing="2xs">
        {group.shapes.map((shape) => {
          const active = activeShape === shape;
          return (
            <Button
              key={shape}
              block
              justifyContent="flex-start"
              variant={active ? "secondary" : "plain"}
              size="small"
              prefix={flowchartShapeIcon(shape)}
              data-testid={`${testIdPrefix}-shape-${shape}`}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                onPick(shape);
              }}
            >
              <MyoxusText component="span" truncate fallbackSlot="body-small">
                {mermaidShapeSyntaxLabel(shape)}
              </MyoxusText>
            </Button>
          );
        })}
      </SimpleGrid>
    </Stack>
  );
}

function SemanticStyleStrip({
  activeStyle,
  disabled,
  mode,
  onSelect,
}: {
  readonly activeStyle: MermaidVisualSemanticStyle | "";
  readonly disabled: boolean;
  readonly mode: "node" | "edge";
  readonly onSelect: (style: MermaidVisualSemanticStyle | "") => void;
}) {
  const t = useI18n();
  return (
    <ToolbarQuickGroup data-testid="flowchart-ribbon-semantic-styles">
      {FLOWCHART_SEMANTIC_STYLES.map((entry) => {
        const swatch = resolveFlowchartSemanticSwatch(entry.value);
        const label = t[entry.labelKey]();
        const active = !disabled && activeStyle === entry.value;
        return (
          <IconButton
            key={entry.value || "default"}
            variant={active ? "secondary" : "plain"}
            size="small"
            disabled={disabled}
            aria-label={label}
            aria-pressed={active}
            tooltip={label}
            tooltipOptions={{ side: "bottom" }}
            data-testid={`flowchart-ribbon-style-${entry.value || "default"}`}
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              onSelect(entry.value);
            }}
          >
            <ColorSwatch
              color={mode === "edge" ? swatch.stroke : swatch.fill}
              outlineColor={swatch.stroke}
              shape={mode === "edge" ? "circle" : "rounded"}
              size={14}
            />
          </IconButton>
        );
      })}
    </ToolbarQuickGroup>
  );
}

export interface FlowchartAuthoringToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

/**
 * Full-width two-row Workflow / Flowchart Studio Ribbon for Edgeless mode,
 * composed on top of the shared `DiagramStudioShell`.
 */
export function FlowchartAuthoringToolbar({
  editor,
  doc,
  readonly = false,
}: FlowchartAuthoringToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(
    () => new FlowchartAuthoringController(editor),
    [editor],
  );
  useEffect(() => () => controller.dispose(), [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  const [openShapeGroup, setOpenShapeGroup] =
    useState<FlowchartShapeGroupId | null>(null);
  const [changeShapeOpen, setChangeShapeOpen] = useState(false);
  const [changeShapeTab, setChangeShapeTab] =
    useState<FlowchartShapeGroupId>("process");
  const [connectOpen, setConnectOpen] = useState(false);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [edgeLabelOpen, setEdgeLabelOpen] = useState(false);
  const [edgeLabelDraft, setEdgeLabelDraft] = useState("");
  const [linkOpen, setLinkOpen] = useState(false);
  const [linkDraft, setLinkDraft] = useState("");
  const [renameGroupOpen, setRenameGroupOpen] = useState(false);
  const [groupTitleDraft, setGroupTitleDraft] = useState("");
  const [commentsOpen, setCommentsOpen] = useState(false);
  const [commentDraft, setCommentDraft] = useState("");

  const closePopovers = useCallback(() => {
    setOpenShapeGroup(null);
    setChangeShapeOpen(false);
    setConnectOpen(false);
    setSourceOpen(false);
    setEdgeLabelOpen(false);
    setLinkOpen(false);
    setRenameGroupOpen(false);
    setCommentsOpen(false);
  }, []);

  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const selectionIdentity =
    state.selectedNode?.id ??
    state.selectedEdge?.id ??
    state.selectedSubgraph?.id ??
    `${state.selectionKind}:${state.selectedNodeIds.join(",")}`;

  useEffect(() => {
    setChangeShapeOpen(false);
    setEdgeLabelOpen(false);
    setLinkOpen(false);
    setRenameGroupOpen(false);
    setCommentsOpen(false);
    setCommentDraft("");
  }, [selectionIdentity]);
  const hasSelection = state.selectionKind !== "none";
  const isNodeSelection =
    state.selectionKind === "node" || state.selectionKind === "multi-node";
  const isSingleNode = state.selectionKind === "node" && state.selectedNode;
  const isEdgeSelection = state.selectionKind === "edge" && state.selectedEdge;
  const isSubgraphSelection =
    state.selectionKind === "subgraph" && state.selectedSubgraph;

  const canConnectTwo =
    !effectiveReadonly && state.selectedNodeIds.length === 2;
  const canConnectFromSingle =
    !effectiveReadonly &&
    state.selectedNodeIds.length === 1 &&
    state.nodes.length >= 2;
  const connectTargets = useMemo(() => {
    const sourceId = state.selectedNodeIds[0];
    if (!sourceId) return [];
    return state.nodes.filter((node) => node.id !== sourceId);
  }, [state.nodes, state.selectedNodeIds]);

  const activeChangeShapeGroup = useMemo(
    () =>
      FLOWCHART_SHAPE_GROUPS.find((group) => group.id === changeShapeTab) ??
      FLOWCHART_SHAPE_GROUPS[0]!,
    [changeShapeTab],
  );

  const textDisabled = effectiveReadonly || !state.textFormat;

  const renderTypographyControls = () => (
    <>
      <IconButton
        variant="plain"
        size="small"
        disabled={textDisabled}
        aria-label={t["com.myoxus.workbook.decrease-font-size"]()}
        tooltip={t["com.myoxus.workbook.decrease-font-size"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-font-dec"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.stepFontSize(-1);
        }}
      >
        <MinusIcon />
      </IconButton>

      <Menu
        contentOptions={{ align: "start" }}
        items={
          <MenuScrollableSection>
            {FLOWCHART_FONT_SIZES.map((size) => {
              const active = state.textFormat?.fontSize === size;
              return (
                <MenuItem
                  key={size}
                  suffixIcon={active ? <CheckIcon /> : undefined}
                  data-testid={`flowchart-ribbon-font-size-${size}`}
                  onClick={() => controller.setTextFormat({ fontSize: size })}
                >
                  {size}
                </MenuItem>
              );
            })}
          </MenuScrollableSection>
        }
      >
        <Button
          variant="plain"
          size="small"
          suffix={<ChevronDownIcon />}
          disabled={textDisabled}
          aria-label={t["com.myoxus.editor.toolbar.font-size"]()}
          tooltip={t["com.myoxus.editor.toolbar.font-size"]()}
          tooltipOptions={{ side: "bottom" }}
          data-testid="flowchart-ribbon-font-size"
          onMouseDown={keepEditorFocus}
        >
          {state.textFormat?.fontSize ?? "—"}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="small"
        disabled={textDisabled}
        aria-label={t["com.myoxus.workbook.increase-font-size"]()}
        tooltip={t["com.myoxus.workbook.increase-font-size"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-font-inc"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.stepFontSize(1);
        }}
      >
        <PlusIcon />
      </IconButton>

      <IconButton
        variant={state.textFormat?.bold ? "secondary" : "plain"}
        size="small"
        disabled={textDisabled}
        aria-label={t["Bold"]()}
        aria-pressed={Boolean(state.textFormat?.bold)}
        tooltip={t["Bold"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-bold"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.setTextFormat({ bold: !state.textFormat?.bold });
        }}
      >
        <BoldIcon />
      </IconButton>

      <IconButton
        variant={state.textFormat?.italic ? "secondary" : "plain"}
        size="small"
        disabled={textDisabled}
        aria-label={t["com.myoxus.editor.keyboard.italic"]()}
        aria-pressed={Boolean(state.textFormat?.italic)}
        tooltip={t["com.myoxus.editor.keyboard.italic"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-italic"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.setTextFormat({ italic: !state.textFormat?.italic });
        }}
      >
        <ItalicIcon />
      </IconButton>
    </>
  );

  const renderCommentsPopover = () => (
    <Popover
      opened={commentsOpen}
      onChange={(next) => {
        if (!next) setCommentDraft("");
        setCommentsOpen(next);
      }}
      position="bottom-start"
      fitViewport
    >
      <PopoverTarget>
        <IconButton
          variant={
            commentsOpen || state.comments.length > 0 ? "secondary" : "plain"
          }
          size="small"
          disabled={effectiveReadonly || !state.hasOwner}
          aria-label={t["com.myoxus.editor.mermaid.visual-comments"]()}
          tooltip={t["com.myoxus.editor.mermaid.visual-comments"]()}
          tooltipOptions={{ side: "bottom" }}
          data-testid="flowchart-ribbon-comments"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            const next = !commentsOpen;
            closePopovers();
            setCommentDraft("");
            setCommentsOpen(next);
          }}
        >
          <MessageSquareTextIcon />
        </IconButton>
      </PopoverTarget>
      <PopoverContent>
        <Stack
          gap="xs"
          w={DIAGRAM_POPOVER_WIDTH.sm}
          data-testid="flowchart-comments-popover"
        >
          <MyoxusText tone="secondary" typographySlot="caption">
            {t["com.myoxus.editor.mermaid.visual-comments"]()}
          </MyoxusText>
          {state.comments.length > 0 && (
            <Stack gap="2xs">
              {state.comments.map((comment) => (
                <Group
                  key={comment.id}
                  justify="space-between"
                  align="center"
                  wrap="nowrap"
                  gap="xs"
                >
                  <MyoxusText truncate fallbackSlot="body-small">
                    {comment.text}
                  </MyoxusText>
                  <IconButton
                    variant="plain"
                    size="small"
                    aria-label={t[
                      "com.myoxus.editor.mermaid.architecture-delete-comment"
                    ]()}
                    onClick={() => controller.deleteComment(comment.id)}
                  >
                    <DeleteIcon />
                  </IconButton>
                </Group>
              ))}
            </Stack>
          )}
          <Group gap="xs" wrap="nowrap">
            <MyoxusTextInput
              value={commentDraft}
              onChange={(value) => setCommentDraft(value)}
              placeholder={t[
                "com.myoxus.editor.mermaid.architecture-add-comment"
              ]()}
              onKeyDown={(event) => {
                if (event.key === "Enter" && commentDraft.trim()) {
                  controller.addComment(commentDraft);
                  setCommentDraft("");
                }
              }}
            />
            <Button
              variant="primary"
              size="small"
              disabled={!commentDraft.trim()}
              onClick={() => {
                controller.addComment(commentDraft);
                setCommentDraft("");
              }}
            >
              {t["com.myoxus.editor.mermaid.architecture-add"]()}
            </Button>
          </Group>
        </Stack>
      </PopoverContent>
    </Popover>
  );

  const primaryTools = (
    <>
      {FLOWCHART_SHAPE_GROUPS.map((group) => {
        const opened = openShapeGroup === group.id;
        const label = t[group.labelKey]();
        return (
          <Popover
            key={group.id}
            opened={opened}
            onChange={(next) => setOpenShapeGroup(next ? group.id : null)}
            position="bottom-start"
            fitViewport
          >
            <PopoverTarget>
              <Button
                variant={opened ? "secondary" : "plain"}
                size="default"
                prefix={flowchartShapeIcon(group.representativeShape)}
                suffix={<ChevronDownIcon />}
                aria-label={t[group.titleKey]()}
                tooltip={opened ? undefined : t[group.titleKey]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid={`flowchart-ribbon-group-${group.id}`}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  const next = !opened;
                  closePopovers();
                  setOpenShapeGroup(next ? group.id : null);
                }}
              >
                {label}
              </Button>
            </PopoverTarget>
            <PopoverContent>
              <ShapeGalleryGrid
                group={group}
                testIdPrefix="flowchart-insert-gallery"
                onPick={(shape) => {
                  controller.addNode(shape);
                  setOpenShapeGroup(null);
                }}
              />
            </PopoverContent>
          </Popover>
        );
      })}

      <Divider orientation="vertical" />

      {canConnectTwo ? (
        <Button
          variant="secondary"
          size="default"
          prefix={<ArrowRightBigIcon />}
          tooltip={t["com.myoxus.editor.mermaid.visual-connect"]()}
          tooltipOptions={{ side: "bottom" }}
          data-testid="flowchart-ribbon-connect"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            controller.connectNodes(
              state.selectedNodeIds[0]!,
              state.selectedNodeIds[1]!,
            );
          }}
        >
          {t["com.myoxus.editor.mermaid.visual-connect"]()}
        </Button>
      ) : (
        <Popover
          opened={connectOpen}
          onChange={setConnectOpen}
          position="bottom-start"
          fitViewport
        >
          <PopoverTarget>
            <Button
              variant={connectOpen ? "secondary" : "plain"}
              size="default"
              prefix={<ArrowRightBigIcon />}
              suffix={<ChevronDownIcon />}
              disabled={!canConnectFromSingle}
              tooltip={t["com.myoxus.editor.mermaid.visual-connect"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid="flowchart-ribbon-connect"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                const next = !connectOpen;
                closePopovers();
                setConnectOpen(next);
              }}
            >
              {t["com.myoxus.editor.mermaid.visual-connect"]()}
            </Button>
          </PopoverTarget>
          <PopoverContent>
            <Stack
              gap="2xs"
              w={DIAGRAM_POPOVER_WIDTH.xs}
              data-testid="flowchart-connect-popover"
            >
              <MyoxusText tone="secondary" typographySlot="caption">
                {t["com.myoxus.editor.mermaid.visual-connect"]()}
              </MyoxusText>
              <Scrollable.Viewport autosize maxHeight="selector">
                <Stack gap="2xs">
                  {connectTargets.map((target) => (
                    <Button
                      key={target.id}
                      block
                      justifyContent="flex-start"
                      variant="plain"
                      size="small"
                      prefix={flowchartShapeIcon(target.shape)}
                      data-testid={`flowchart-connect-target-${target.id}`}
                      onClick={() => {
                        controller.connectNodes(
                          state.selectedNodeIds[0]!,
                          target.id,
                        );
                        setConnectOpen(false);
                      }}
                    >
                      <MyoxusText component="span" truncate>
                        {target.label}
                      </MyoxusText>
                    </Button>
                  ))}
                </Stack>
              </Scrollable.Viewport>
            </Stack>
          </PopoverContent>
        </Popover>
      )}

      <Button
        variant="plain"
        size="default"
        prefix={<GroupIcon />}
        tooltip={t["com.myoxus.editor.mermaid.visual-add-subgraph"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-add-group"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.addSubgraph();
        }}
      >
        {t["com.myoxus.keyboardShortcuts.group"]()}
      </Button>

      <Divider orientation="vertical" />

      <Menu
        contentOptions={{ align: "start" }}
        items={FLOWCHART_DIRECTIONS.map((dir) => (
          <MenuItem
            key={dir.value}
            suffixIcon={
              state.direction === dir.value ? <CheckIcon /> : undefined
            }
            data-testid={`flowchart-direction-${dir.value}`}
            onClick={() => controller.setDirection(dir.value)}
          >
            {t[dir.labelKey]()}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="default"
          prefix={<WorkflowIcon />}
          suffix={<ChevronDownIcon />}
          aria-label={t["com.myoxus.flowchart.toolbar.direction"]()}
          tooltip={t["com.myoxus.flowchart.toolbar.direction"]()}
          tooltipOptions={{ side: "bottom" }}
          data-testid="flowchart-ribbon-direction"
          onMouseDown={keepEditorFocus}
        >
          {state.direction}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="default"
        disabled={state.nodeCount === 0}
        aria-label={t["com.myoxus.editor.mermaid.class-apply-layout"]()}
        tooltip={t["com.myoxus.editor.mermaid.class-apply-layout"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-auto-layout"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.applyAutoLayout();
        }}
      >
        <LayoutIcon />
      </IconButton>
    </>
  );

  const secondaryTools = isEdgeSelection ? (
    <>
      <Popover
        opened={edgeLabelOpen}
        onChange={setEdgeLabelOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={edgeLabelOpen ? "secondary" : "plain"}
            size="small"
            prefix={<EditIcon />}
            data-testid="flowchart-ribbon-edge-label"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !edgeLabelOpen;
              closePopovers();
              setEdgeLabelDraft(state.selectedEdge?.label ?? "");
              setEdgeLabelOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.md}>
              {state.selectedEdge.label ||
                t["com.myoxus.flowchart.toolbar.edge-label"]()}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Group gap="xs" w={DIAGRAM_POPOVER_WIDTH.compact} wrap="nowrap">
            <MyoxusTextInput
              value={edgeLabelDraft}
              onChange={(value) => setEdgeLabelDraft(value)}
              placeholder={t["com.myoxus.flowchart.toolbar.edge-label"]()}
              data-testid="flowchart-edge-label-input"
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  controller.renameSelectedEdge(edgeLabelDraft);
                  setEdgeLabelOpen(false);
                }
              }}
            />
            <Button
              variant="primary"
              size="small"
              data-testid="flowchart-edge-label-apply"
              onClick={() => {
                controller.renameSelectedEdge(edgeLabelDraft);
                setEdgeLabelOpen(false);
              }}
            >
              {t["com.myoxus.editor.mermaid.architecture-apply"]()}
            </Button>
          </Group>
        </PopoverContent>
      </Popover>

      <Divider orientation="vertical" />

      <ToolbarQuickGroup data-testid="flowchart-ribbon-edge-line-style">
        {EDGE_LINE_STYLES.map((entry) => {
          const active = state.selectedEdge?.style === entry.value;
          return (
            <Button
              key={entry.value}
              variant={active ? "secondary" : "plain"}
              size="small"
              aria-pressed={active}
              data-testid={`flowchart-edge-style-${entry.value}`}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                controller.setEdgeStyle(entry.value);
              }}
            >
              {t[entry.labelKey]()}
            </Button>
          );
        })}
      </ToolbarQuickGroup>

      <Menu
        contentOptions={{ align: "start" }}
        items={EDGE_LINK_TYPES.map((entry) => (
          <MenuItem
            key={entry.value}
            suffixIcon={
              state.selectedEdge?.linkType === entry.value ? (
                <CheckIcon />
              ) : undefined
            }
            data-testid={`flowchart-edge-link-${entry.value}`}
            onClick={() => controller.setEdgeLinkType(entry.value)}
          >
            {t[entry.labelKey]()}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={<LineStyleIcon />}
          suffix={<ChevronDownIcon />}
          tooltip={t["com.myoxus.flowchart.toolbar.edge-arrow"]()}
          tooltipOptions={{ side: "bottom" }}
          data-testid="flowchart-ribbon-edge-arrow"
          onMouseDown={keepEditorFocus}
        >
          {t[
            EDGE_LINK_TYPES.find(
              (item) => item.value === state.selectedEdge?.linkType,
            )?.labelKey ?? "com.myoxus.editor.mermaid.option-arrow"
          ]()}
        </Button>
      </Menu>

      <Divider orientation="vertical" />

      <SemanticStyleStrip
        activeStyle={state.selectedEdge.semanticStyle}
        disabled={false}
        mode="edge"
        onSelect={(style) => controller.setSemanticStyle(style)}
      />

      <Divider orientation="vertical" />

      {renderTypographyControls()}

      <Divider orientation="vertical" />

      {renderCommentsPopover()}

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : isSubgraphSelection ? (
    <>
      <Popover
        opened={renameGroupOpen}
        onChange={setRenameGroupOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={renameGroupOpen ? "secondary" : "plain"}
            size="small"
            prefix={<EditIcon />}
            data-testid="flowchart-ribbon-rename-group"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !renameGroupOpen;
              closePopovers();
              setGroupTitleDraft(state.selectedSubgraph?.title ?? "");
              setRenameGroupOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {state.selectedSubgraph.title}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Group gap="xs" w={DIAGRAM_POPOVER_WIDTH.compact} wrap="nowrap">
            <MyoxusTextInput
              value={groupTitleDraft}
              onChange={(value) => setGroupTitleDraft(value)}
              placeholder={t["com.myoxus.flowchart.toolbar.rename-group"]()}
              onKeyDown={(event) => {
                if (event.key === "Enter" && groupTitleDraft.trim()) {
                  controller.renameSelectedSubgraph(groupTitleDraft);
                  setRenameGroupOpen(false);
                }
              }}
            />
            <Button
              variant="primary"
              size="small"
              disabled={!groupTitleDraft.trim()}
              onClick={() => {
                controller.renameSelectedSubgraph(groupTitleDraft);
                setRenameGroupOpen(false);
              }}
            >
              {t["com.myoxus.editor.mermaid.architecture-apply"]()}
            </Button>
          </Group>
        </PopoverContent>
      </Popover>

      <Menu
        contentOptions={{ align: "start" }}
        items={
          <>
            <MenuItem
              suffixIcon={
                !state.selectedSubgraph.direction ? <CheckIcon /> : undefined
              }
              onClick={() => controller.setSubgraphDirection("")}
            >
              {t["com.myoxus.editor.mermaid.option-default"]()}
            </MenuItem>
            <MenuSeparator />
            {FLOWCHART_DIRECTIONS.map((dir) => (
              <MenuItem
                key={dir.value}
                suffixIcon={
                  state.selectedSubgraph?.direction === dir.value ? (
                    <CheckIcon />
                  ) : undefined
                }
                onClick={() => controller.setSubgraphDirection(dir.value)}
              >
                {t[dir.labelKey]()}
              </MenuItem>
            ))}
          </>
        }
      >
        <Button
          variant="plain"
          size="small"
          prefix={<WorkflowIcon />}
          suffix={<ChevronDownIcon />}
          data-testid="flowchart-ribbon-group-direction"
          onMouseDown={keepEditorFocus}
        >
          {state.selectedSubgraph.direction ??
            t["com.myoxus.editor.mermaid.option-default"]()}
        </Button>
      </Menu>

      {state.selectedSubgraph.parentOptions.length > 0 && (
        <Menu
          contentOptions={{ align: "start" }}
          items={
            <>
              <MenuItem
                suffixIcon={
                  !state.selectedSubgraph.parentId ? <CheckIcon /> : undefined
                }
                onClick={() => controller.reparentSelectedSubgraph("")}
              >
                {t["com.myoxus.editor.mermaid.option-default"]()}
              </MenuItem>
              {state.selectedSubgraph.parentOptions.map((parent) => (
                <MenuItem
                  key={parent.id}
                  suffixIcon={
                    state.selectedSubgraph?.parentId === parent.id ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  onClick={() => controller.reparentSelectedSubgraph(parent.id)}
                >
                  {parent.title}
                </MenuItem>
              ))}
            </>
          }
        >
          <Button
            variant="plain"
            size="small"
            prefix={<GroupIcon />}
            suffix={<ChevronDownIcon />}
            onMouseDown={keepEditorFocus}
          >
            {t["com.myoxus.keyboardShortcuts.group"]()}
          </Button>
        </Menu>
      )}

      <IconButton
        variant="plain"
        size="small"
        disabled={!state.selectedSubgraph.canMoveUp}
        aria-label={t["com.myoxus.keyboardShortcuts.moveUp"]()}
        tooltip={t["com.myoxus.keyboardShortcuts.moveUp"]()}
        tooltipOptions={{ side: "bottom" }}
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.reorderSelectedSubgraph("up");
        }}
      >
        <ArrowUpBigIcon />
      </IconButton>
      <IconButton
        variant="plain"
        size="small"
        disabled={!state.selectedSubgraph.canMoveDown}
        aria-label={t["com.myoxus.keyboardShortcuts.moveDown"]()}
        tooltip={t["com.myoxus.keyboardShortcuts.moveDown"]()}
        tooltipOptions={{ side: "bottom" }}
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.reorderSelectedSubgraph("down");
        }}
      >
        <ArrowDownBigIcon />
      </IconButton>

      <Divider orientation="vertical" />

      {renderTypographyControls()}

      <Divider orientation="vertical" />

      {renderCommentsPopover()}

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-delete"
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
      <Popover
        opened={changeShapeOpen}
        onChange={setChangeShapeOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={changeShapeOpen ? "secondary" : "plain"}
            size="small"
            disabled={!isNodeSelection}
            prefix={
              isSingleNode
                ? flowchartShapeIcon(state.selectedNode.shape)
                : flowchartShapeIcon("rect")
            }
            suffix={<ChevronDownIcon />}
            aria-label={t["com.myoxus.flowchart.toolbar.change-shape"]()}
            tooltip={t["com.myoxus.flowchart.toolbar.change-shape"]()}
            tooltipOptions={{ side: "bottom" }}
            data-testid="flowchart-ribbon-change-shape"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !changeShapeOpen;
              closePopovers();
              if (next && state.selectedNode) {
                const ownerGroup = FLOWCHART_SHAPE_GROUPS.find((g) =>
                  g.shapes.includes(state.selectedNode!.shape),
                );
                if (ownerGroup) setChangeShapeTab(ownerGroup.id);
              }
              setChangeShapeOpen(next);
            }}
          >
            <MyoxusText
              component="span"
              truncate
              maw={DIAGRAM_LABEL_MAW.compact}
            >
              {isSingleNode
                ? mermaidShapeSyntaxLabel(state.selectedNode.shape)
                : t["com.myoxus.flowchart.toolbar.change-shape"]()}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack gap="xs" data-testid="flowchart-change-shape-popover">
            <Group gap="2xs" wrap="nowrap">
              {FLOWCHART_SHAPE_GROUPS.map((group) => (
                <Button
                  key={group.id}
                  variant={changeShapeTab === group.id ? "secondary" : "plain"}
                  size="small"
                  onMouseDown={keepEditorFocus}
                  onClick={() => setChangeShapeTab(group.id)}
                >
                  {t[group.labelKey]()}
                </Button>
              ))}
            </Group>
            <ShapeGalleryGrid
              group={activeChangeShapeGroup}
              activeShape={state.selectedNode?.shape}
              testIdPrefix="flowchart-change-gallery"
              onPick={(shape) => {
                controller.setSelectedNodeShape(shape);
                setChangeShapeOpen(false);
              }}
            />
          </Stack>
        </PopoverContent>
      </Popover>

      <Divider orientation="vertical" />

      <SemanticStyleStrip
        activeStyle={state.selectedNode?.style ?? ""}
        disabled={!isNodeSelection}
        mode="node"
        onSelect={(style) => controller.setSemanticStyle(style)}
      />

      <Divider orientation="vertical" />

      {renderTypographyControls()}

      <Divider orientation="vertical" />

      {state.subgraphs.length > 0 && (
        <Menu
          contentOptions={{ align: "start" }}
          items={
            <>
              <MenuItem
                suffixIcon={
                  !state.selectedNode?.subgraphId ? <CheckIcon /> : undefined
                }
                onClick={() => controller.assignNodeGroup("")}
              >
                {t["com.myoxus.editor.mermaid.option-default"]()}
              </MenuItem>
              {state.subgraphs.map((group) => (
                <MenuItem
                  key={group.id}
                  suffixIcon={
                    state.selectedNode?.subgraphId === group.id ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  onClick={() => controller.assignNodeGroup(group.id)}
                >
                  {group.title}
                </MenuItem>
              ))}
            </>
          }
        >
          <Button
            variant="plain"
            size="small"
            disabled={!isNodeSelection}
            prefix={<GroupIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="flowchart-ribbon-assign-group"
            onMouseDown={keepEditorFocus}
          >
            {t["com.myoxus.keyboardShortcuts.group"]()}
          </Button>
        </Menu>
      )}

      <Popover
        opened={linkOpen}
        onChange={setLinkOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <IconButton
            variant={
              linkOpen || Boolean(state.selectedNode?.linkUrl)
                ? "secondary"
                : "plain"
            }
            size="small"
            disabled={!isSingleNode}
            aria-label={t["com.myoxus.editor.keyboard.link"]()}
            tooltip={t["com.myoxus.editor.keyboard.link"]()}
            tooltipOptions={{ side: "bottom" }}
            data-testid="flowchart-ribbon-node-link"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !linkOpen;
              closePopovers();
              setLinkDraft(state.selectedNode?.linkUrl ?? "");
              setLinkOpen(next);
            }}
          >
            <LinkIcon />
          </IconButton>
        </PopoverTarget>
        <PopoverContent>
          <Group gap="xs" w={DIAGRAM_POPOVER_WIDTH.sm} wrap="nowrap">
            <MyoxusTextInput
              value={linkDraft}
              onChange={(value) => setLinkDraft(value)}
              placeholder="https://..."
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  controller.setNodeLink(linkDraft);
                  setLinkOpen(false);
                }
              }}
            />
            <Button
              variant="primary"
              size="small"
              onClick={() => {
                controller.setNodeLink(linkDraft);
                setLinkOpen(false);
              }}
            >
              {t["com.myoxus.editor.mermaid.architecture-apply"]()}
            </Button>
          </Group>
        </PopoverContent>
      </Popover>

      {renderCommentsPopover()}

      <Divider orientation="vertical" />

      <IconButton
        variant="plain"
        size="small"
        disabled={!isNodeSelection}
        aria-label={t["com.myoxus.editor.keyboard.duplicate"]()}
        tooltip={t["com.myoxus.editor.keyboard.duplicate"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-duplicate"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.duplicateSelection();
        }}
      >
        <DuplicateIcon />
      </IconButton>

      <IconButton
        variant="plain"
        size="small"
        disabled={!hasSelection}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="flowchart-ribbon-delete"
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
      ariaLabel={t["com.myoxus.flowchart.toolbar.label"]()}
      toolbarTestId="flowchart-authoring-toolbar"
      testIdPrefix="flowchart"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="flowchart"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "Flowchart")}
      onExportSvg={() => void controller.exportSvg(docTitle || "Flowchart")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={
        !hasSelection && state.nodeCount === 0 && state.subgraphCount === 0
      }
      blankHint={t["com.myoxus.flowchart.toolbar.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
