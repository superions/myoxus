// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftRightIcon,
  ArrowRightBigIcon,
  ArrowShapeIcon,
  CheckIcon,
  ChevronDownIcon,
  CircleIcon,
  DatabaseIcon,
  DeleteIcon,
  DiamondIcon,
  EditIcon,
  FrameIcon,
  GridIcon,
  HexagonIcon,
  LayoutIcon,
  MinusIcon,
  RoundedRectangleIcon,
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
  Stack,
} from "@myoxus/ui-facade";
import type {
  MermaidBlockDirection,
  MermaidBlockNodeSyntax,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import {
  blurTarget,
  DiagramStudioGalleryGrid,
  DiagramStudioShell,
  keepEditorFocus,
  type DiagramStudioGalleryItem,
} from "../shell";
import { BlockStudioController } from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

export interface BlockStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

const BLOCK_SHAPE_GALLERY: readonly {
  readonly syntax: MermaidBlockNodeSyntax;
  readonly label: string;
}[] = [
  { syntax: "rectangle", label: "Rectangle" },
  { syntax: "rounded", label: "Rounded" },
  { syntax: "stadium", label: "Stadium" },
  { syntax: "cylinder", label: "Database" },
  { syntax: "diamond", label: "Diamond" },
  { syntax: "hexagon", label: "Hexagon" },
  { syntax: "circle", label: "Circle" },
  { syntax: "doublecircle", label: "Double circle" },
  { syntax: "subroutine", label: "Subroutine" },
  { syntax: "block-arrow", label: "Block arrow" },
];

const BLOCK_CONNECTION_TOKENS: readonly {
  readonly token: string;
  readonly label: string;
}[] = [
  { token: "-->", label: "Arrow (-->)" },
  { token: "---", label: "Line (---)" },
  { token: "-.->", label: "Dotted (-.->)" },
  { token: "==>", label: "Thick (==>)" },
  { token: "<-->", label: "Bidirectional (<-->)" },
];

const BLOCK_COLUMN_OPTIONS: readonly {
  readonly value: number;
  readonly label: string;
}[] = [
  { value: -1, label: "Auto" },
  { value: 1, label: "1" },
  { value: 2, label: "2" },
  { value: 3, label: "3" },
  { value: 4, label: "4" },
  { value: 5, label: "5" },
  { value: 6, label: "6" },
];

const BLOCK_SPANS = [1, 2, 3, 4, 5, 6] as const;

const ARROW_DIRECTIONS: readonly MermaidBlockDirection[] = [
  "right",
  "left",
  "down",
  "up",
  "x",
  "y",
];

function iconForBlockSyntax(syntax: MermaidBlockNodeSyntax) {
  switch (syntax) {
    case "rounded":
    case "stadium":
      return <RoundedRectangleIcon />;
    case "cylinder":
      return <DatabaseIcon />;
    case "diamond":
      return <DiamondIcon />;
    case "hexagon":
      return <HexagonIcon />;
    case "circle":
    case "doublecircle":
      return <CircleIcon />;
    case "block-arrow":
      return <ArrowShapeIcon />;
    default:
      return <SquareIcon />;
  }
}

export function BlockStudioToolbar({
  editor,
  doc,
  readonly = false,
}: BlockStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(() => new BlockStudioController(editor), [editor]);
  useEffect(() => () => controller.dispose(), [controller]);
  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );
  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const [blocksOpen, setBlocksOpen] = useState(false);
  const [connectOpen, setConnectOpen] = useState(false);
  const [connFrom, setConnFrom] = useState("");
  const [connTo, setConnTo] = useState("");
  const [connToken, setConnToken] = useState("-->");
  const [connLabel, setConnLabel] = useState("");

  const [renameOpen, setRenameOpen] = useState(false);
  const [renameDraft, setRenameDraft] = useState("");
  const [shapeOpen, setShapeOpen] = useState(false);
  const [edgeLabelOpen, setEdgeLabelOpen] = useState(false);
  const [edgeLabelDraft, setEdgeLabelDraft] = useState("");
  const [sourceOpen, setSourceOpen] = useState(false);

  const selectionIdentity =
    state.selectedNode?.sourceKey ??
    state.selectedGroup?.sourceKey ??
    state.selectedSpace?.sourceKey ??
    state.selectedEdge?.sourceKey ??
    `count:${state.selectedCount}`;

  useEffect(() => {
    setRenameOpen(false);
    setShapeOpen(false);
    setEdgeLabelOpen(false);
  }, [selectionIdentity]);

  const closePopovers = () => {
    setBlocksOpen(false);
    setConnectOpen(false);
    setRenameOpen(false);
    setShapeOpen(false);
    setEdgeLabelOpen(false);
    setSourceOpen(false);
  };

  const openConnectBuilder = () => {
    const firstId =
      state.selectedNode?.id ??
      (state.selectedGroup?.explicitId ? state.selectedGroup.id : undefined) ??
      state.connectableItems[0]?.id ??
      "";
    const secondId =
      state.connectableItems.find((item) => item.id !== firstId)?.id ?? firstId;
    setConnFrom(firstId);
    setConnTo(secondId);
    setConnToken("-->");
    setConnLabel("");
    setConnectOpen(true);
  };

  const galleryItems: readonly DiagramStudioGalleryItem[] =
    BLOCK_SHAPE_GALLERY.map((item) => ({
      id: item.syntax,
      label: item.label,
      icon: iconForBlockSyntax(item.syntax),
    }));

  const canConnect = state.connectableItems.length >= 2;
  const activeColumnsLabel =
    state.columns <= 0 ? "Auto" : String(state.columns);

  const primaryTools = (
    <>
      <Popover
        opened={blocksOpen}
        onChange={setBlocksOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={blocksOpen ? "secondary" : "plain"}
            size="default"
            prefix={<SquareIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="block-ribbon-blocks"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !blocksOpen;
              closePopovers();
              setBlocksOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.block.blocks"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.block.blocks"]()}
            items={galleryItems}
            testIdPrefix="block-shape-gallery"
            onPick={(syntax) => {
              controller.addBlock(syntax as MermaidBlockNodeSyntax);
              setBlocksOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Button
        variant="plain"
        size="default"
        prefix={<FrameIcon />}
        data-testid="block-ribbon-composite"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          closePopovers();
          controller.addComposite();
        }}
      >
        {t["com.myoxus.editor.mermaid.block-composite"]()}
      </Button>

      <Button
        variant="plain"
        size="default"
        prefix={<MinusIcon />}
        data-testid="block-ribbon-space"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          closePopovers();
          controller.addSpace();
        }}
      >
        {t["com.myoxus.editor.mermaid.block-space"]()}
      </Button>

      <Divider orientation="vertical" />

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
            prefix={<ArrowLeftRightIcon />}
            suffix={<ChevronDownIcon />}
            disabled={!canConnect}
            data-testid="block-ribbon-connect"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !connectOpen;
              closePopovers();
              if (next) openConnectBuilder();
            }}
          >
            {t["com.myoxus.editor.mermaid.visual-connect"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.lgPlus}
            data-testid="block-connect-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.editor.mermaid.visual-connect"]()}
            </MyoxusText>
            <Group gap="xs" wrap="nowrap">
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={state.connectableItems.map((item) => (
                  <MenuItem
                    key={`from-${item.id}`}
                    suffixIcon={
                      connFrom === item.id ? <CheckIcon /> : undefined
                    }
                    onClick={() => setConnFrom(item.id)}
                  >
                    {item.label}
                  </MenuItem>
                ))}
              >
                <Button
                  variant="secondary"
                  size="small"
                  suffix={<ChevronDownIcon />}
                  data-testid="block-conn-from"
                >
                  <MyoxusText
                    component="span"
                    truncate
                    maw={DIAGRAM_LABEL_MAW.compact}
                  >
                    {state.connectableItems.find((i) => i.id === connFrom)
                      ?.label ?? connFrom}
                  </MyoxusText>
                </Button>
              </Menu>
              <ArrowRightBigIcon />
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={state.connectableItems.map((item) => (
                  <MenuItem
                    key={`to-${item.id}`}
                    suffixIcon={connTo === item.id ? <CheckIcon /> : undefined}
                    onClick={() => setConnTo(item.id)}
                  >
                    {item.label}
                  </MenuItem>
                ))}
              >
                <Button
                  variant="secondary"
                  size="small"
                  suffix={<ChevronDownIcon />}
                  data-testid="block-conn-to"
                >
                  <MyoxusText
                    component="span"
                    truncate
                    maw={DIAGRAM_LABEL_MAW.compact}
                  >
                    {state.connectableItems.find((i) => i.id === connTo)
                      ?.label ?? connTo}
                  </MyoxusText>
                </Button>
              </Menu>
            </Group>
            <Menu
              noPortal
              contentOptions={{ align: "start" }}
              items={BLOCK_CONNECTION_TOKENS.map((opt) => (
                <MenuItem
                  key={opt.token}
                  suffixIcon={
                    connToken === opt.token ? <CheckIcon /> : undefined
                  }
                  onClick={() => setConnToken(opt.token)}
                >
                  {opt.label}
                </MenuItem>
              ))}
            >
              <Button
                block
                justifyContent="space-between"
                variant="plain"
                size="small"
                prefix={<ArrowLeftRightIcon />}
                suffix={<ChevronDownIcon />}
              >
                {BLOCK_CONNECTION_TOKENS.find((o) => o.token === connToken)
                  ?.label ?? connToken}
              </Button>
            </Menu>
            <Group gap="xs" wrap="nowrap">
              <MyoxusTextInput
                value={connLabel}
                onChange={setConnLabel}
                placeholder={t[
                  "com.myoxus.editor.mermaid.selected-edge-label"
                ]()}
                data-testid="block-conn-label"
                onKeyDown={(event) => {
                  if (event.key === "Enter" && connFrom && connTo) {
                    controller.addConnection({
                      from: connFrom,
                      to: connTo,
                      token: connToken,
                      label: connLabel,
                    });
                    setConnectOpen(false);
                  }
                }}
              />
              <Button
                variant="primary"
                size="small"
                disabled={!connFrom || !connTo}
                data-testid="block-conn-apply"
                onClick={() => {
                  if (!connFrom || !connTo) return;
                  controller.addConnection({
                    from: connFrom,
                    to: connTo,
                    token: connToken,
                    label: connLabel,
                  });
                  setConnectOpen(false);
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
        items={BLOCK_COLUMN_OPTIONS.map((opt) => (
          <MenuItem
            key={opt.value}
            data-testid={`block-columns-${opt.value}`}
            suffixIcon={state.columns === opt.value ? <CheckIcon /> : undefined}
            onClick={() => controller.setColumns(opt.value, false)}
          >
            {opt.label}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="default"
          prefix={<GridIcon />}
          suffix={<ChevronDownIcon />}
          data-testid="block-ribbon-columns"
          onMouseDown={keepEditorFocus}
        >
          {`${t["com.myoxus.diagram.studio.block.columns"]()}: ${activeColumnsLabel}`}
        </Button>
      </Menu>
    </>
  );

  const selectedBlockOrGroup = state.selectedNode ?? state.selectedGroup;

  const secondaryTools = selectedBlockOrGroup ? (
    <>
      <Popover
        opened={renameOpen}
        onChange={setRenameOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={renameOpen ? "secondary" : "plain"}
            size="small"
            prefix={<EditIcon />}
            data-testid="block-ribbon-rename"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !renameOpen;
              closePopovers();
              if (next) {
                setRenameDraft(
                  selectedBlockOrGroup.label || selectedBlockOrGroup.id,
                );
                setRenameOpen(true);
              }
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {selectedBlockOrGroup.label || selectedBlockOrGroup.id}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.compact}
            data-testid="block-rename-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["Rename"]()}
            </MyoxusText>
            <MyoxusTextInput
              value={renameDraft}
              onChange={setRenameDraft}
              data-testid="block-rename-input"
              onKeyDown={(event) => {
                if (event.key === "Enter" && renameDraft.trim()) {
                  controller.updateSelectedBlock({ label: renameDraft.trim() });
                  setRenameOpen(false);
                }
              }}
            />
            <Group justify="flex-end">
              <Button
                variant="primary"
                size="small"
                disabled={!renameDraft.trim()}
                data-testid="block-rename-apply"
                onClick={() => {
                  controller.updateSelectedBlock({ label: renameDraft.trim() });
                  setRenameOpen(false);
                }}
              >
                {t["com.myoxus.editor.mermaid.architecture-apply"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

      {state.selectedNode && (
        <Popover
          opened={shapeOpen}
          onChange={setShapeOpen}
          position="bottom-start"
          fitViewport
        >
          <PopoverTarget>
            <Button
              variant={shapeOpen ? "secondary" : "plain"}
              size="small"
              prefix={iconForBlockSyntax(state.selectedNode.syntax)}
              suffix={<ChevronDownIcon />}
              data-testid="block-ribbon-shape"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                const next = !shapeOpen;
                closePopovers();
                setShapeOpen(next);
              }}
            >
              {BLOCK_SHAPE_GALLERY.find(
                (item) => item.syntax === state.selectedNode?.syntax,
              )?.label ?? state.selectedNode.syntax}
            </Button>
          </PopoverTarget>
          <PopoverContent>
            <DiagramStudioGalleryGrid
              title={t["com.myoxus.diagram.studio.mindmap.shape"]()}
              items={galleryItems.map((item) => ({
                ...item,
                active: item.id === state.selectedNode?.syntax,
              }))}
              testIdPrefix="block-row2-shape-gallery"
              onPick={(syntax) => {
                controller.updateSelectedBlock({
                  syntax: syntax as MermaidBlockNodeSyntax,
                  ...(syntax === "block-arrow"
                    ? { directions: ["right"] }
                    : {}),
                });
                setShapeOpen(false);
              }}
            />
          </PopoverContent>
        </Popover>
      )}

      {state.selectedNode?.syntax === "block-arrow" && (
        <Menu
          contentOptions={{ align: "start" }}
          items={ARROW_DIRECTIONS.map((dir) => (
            <MenuItem
              key={dir}
              suffixIcon={
                state.selectedNode?.directions[0] === dir ? (
                  <CheckIcon />
                ) : undefined
              }
              onClick={() =>
                controller.updateSelectedBlock({ directions: [dir] })
              }
            >
              {dir}
            </MenuItem>
          ))}
        >
          <Button
            variant="plain"
            size="small"
            prefix={<ArrowShapeIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="block-ribbon-arrow-dir"
            onMouseDown={keepEditorFocus}
          >
            {state.selectedNode.directions[0] ?? "right"}
          </Button>
        </Menu>
      )}

      {state.selectedGroup && (
        <Menu
          contentOptions={{ align: "start" }}
          items={BLOCK_COLUMN_OPTIONS.map((opt) => (
            <MenuItem
              key={opt.value}
              suffixIcon={
                state.selectedGroup?.columns === opt.value ? (
                  <CheckIcon />
                ) : undefined
              }
              onClick={() => controller.setColumns(opt.value, true)}
            >
              {opt.label}
            </MenuItem>
          ))}
        >
          <Button
            variant="plain"
            size="small"
            prefix={<GridIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="block-ribbon-group-columns"
            onMouseDown={keepEditorFocus}
          >
            {`${t["com.myoxus.diagram.studio.block.columns"]()}: ${
              state.selectedGroup.columns <= 0
                ? "Auto"
                : state.selectedGroup.columns
            }`}
          </Button>
        </Menu>
      )}

      <Menu
        contentOptions={{ align: "start" }}
        items={BLOCK_SPANS.map((span) => (
          <MenuItem
            key={span}
            data-testid={`block-span-${span}`}
            suffixIcon={
              selectedBlockOrGroup.span === span ? <CheckIcon /> : undefined
            }
            onClick={() => controller.updateSelectedBlock({ span })}
          >
            {`${t["com.myoxus.editor.mermaid.block-span"]()}: ${span}`}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={<LayoutIcon />}
          suffix={<ChevronDownIcon />}
          data-testid="block-ribbon-span"
          onMouseDown={keepEditorFocus}
        >
          {`${t["com.myoxus.editor.mermaid.block-span"]()}: ${selectedBlockOrGroup.span}`}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="block-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedSpace ? (
    <>
      <Menu
        contentOptions={{ align: "start" }}
        items={BLOCK_SPANS.map((span) => (
          <MenuItem
            key={span}
            suffixIcon={
              state.selectedSpace?.span === span ? <CheckIcon /> : undefined
            }
            onClick={() => controller.updateSelectedSpace(span)}
          >
            {`${t["com.myoxus.editor.mermaid.block-span"]()}: ${span}`}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={<MinusIcon />}
          suffix={<ChevronDownIcon />}
          data-testid="block-ribbon-space-span"
          onMouseDown={keepEditorFocus}
        >
          {`${t["com.myoxus.editor.mermaid.block-space"]()}: ${state.selectedSpace.span}`}
        </Button>
      </Menu>
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="block-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedEdge ? (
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
            data-testid="block-ribbon-edge-label"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !edgeLabelOpen;
              closePopovers();
              if (next) {
                setEdgeLabelDraft(state.selectedEdge?.label ?? "");
                setEdgeLabelOpen(true);
              }
            }}
          >
            {state.selectedEdge.label ||
              t["com.myoxus.editor.mermaid.selected-edge-label"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.compact}
            data-testid="block-edge-label-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.editor.mermaid.selected-edge-label"]()}
            </MyoxusText>
            <MyoxusTextInput
              value={edgeLabelDraft}
              onChange={setEdgeLabelDraft}
              data-testid="block-edge-label-input"
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  controller.updateSelectedEdge({ label: edgeLabelDraft });
                  setEdgeLabelOpen(false);
                }
              }}
            />
            <Group justify="flex-end">
              <Button
                variant="primary"
                size="small"
                data-testid="block-edge-label-apply"
                onClick={() => {
                  controller.updateSelectedEdge({ label: edgeLabelDraft });
                  setEdgeLabelOpen(false);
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
        items={BLOCK_CONNECTION_TOKENS.map((opt) => (
          <MenuItem
            key={opt.token}
            suffixIcon={
              state.selectedEdge?.token === opt.token ? (
                <CheckIcon />
              ) : undefined
            }
            onClick={() => controller.updateSelectedEdge({ token: opt.token })}
          >
            {opt.label}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={<ArrowLeftRightIcon />}
          suffix={<ChevronDownIcon />}
          data-testid="block-ribbon-edge-style"
          onMouseDown={keepEditorFocus}
        >
          {state.selectedEdge.token}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="block-ribbon-delete"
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
      <Button variant="plain" size="small" disabled prefix={<SquareIcon />}>
        {t["com.myoxus.diagram.studio.block.blocks"]()}
      </Button>
      <Button variant="plain" size="small" disabled prefix={<LayoutIcon />}>
        {t["com.myoxus.editor.mermaid.block-span"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectedCount === 0}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="block-ribbon-delete"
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
      ariaLabel={t["com.myoxus.diagram.studio.block.label"]()}
      toolbarTestId="block-studio-toolbar"
      testIdPrefix="block"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="block"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "block")}
      onExportSvg={() => void controller.exportSvg(docTitle || "block")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={state.nodes.length === 0 && state.groups.length === 0}
      blankHint={t["com.myoxus.diagram.studio.block.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
