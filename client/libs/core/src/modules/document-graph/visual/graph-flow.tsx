// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import "@xyflow/react/dist/base.css";

import { DocumentHoverPreview } from "@myoxus/core/components/myoxus/reference-link/document-hover-preview";
import { useI18n } from "@myoxus/i18n";
import {
  DatabaseIcon,
  LinkIcon,
  ResetIcon,
  ZoomDownIcon,
  ZoomUpIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Box,
  Card,
  ColorSwatch,
  Group,
  IconButton,
  IconButtonGroup,
  MyoxusText,
  SelectableCardRow,
  Stack,
  type TagColorRole,
  useThemeValue,
} from "@myoxus/ui-facade";
import {
  BaseEdge,
  type Edge,
  type EdgeProps,
  getBezierPath,
  Handle,
  type Node,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useNodesState,
  useReactFlow,
} from "@xyflow/react";
import {
  type CSSProperties,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { documentGraphTargetKey } from "../model";
import type {
  DocumentGraphDatabaseModel,
  DocumentGraphDatabaseReference,
  DocumentGraphEdgeModel,
  DocumentGraphNodeModel,
  DocumentGraphSelection,
  DocumentGraphViewModel,
} from "../model";
import { type GraphPosition, layoutDocumentGraph } from "./graph-layout";

export type GraphColorBy = "none" | "tag" | "status" | "type";

export type GraphNodeDisplayMode = "auto" | "cards" | "dots";

export const GRAPH_AUTO_DOT_THRESHOLD = 40;

export type GraphNodeTagInfo = {
  name: string;
  color: TagColorRole;
};

type DocumentNodeData = {
  kind: "document";
  node: DocumentGraphNodeModel;
  selection: DocumentGraphSelection;
  selected: boolean;
  isFocused: boolean;
  dimmed: boolean;
  colorBy: GraphColorBy;
  displayMode: "cards" | "dots";
  primaryTag: GraphNodeTagInfo | null;
  extraTagCount: number;
  relationDegree: number;
  relationCount: string;
  labels: Pick<GraphFlowProps["labels"], "deleted" | "document" | "redacted">;
};

type DatabaseNodeData = {
  kind: "database";
  database: DocumentGraphDatabaseModel;
  selection: DocumentGraphSelection;
  selected: boolean;
  dimmed: boolean;
  displayMode: "cards" | "dots";
  databaseLabel: string;
  relationCount: string;
};

type GraphNodeData = DocumentNodeData | DatabaseNodeData;

type GraphEdgeData =
  | {
      kind: "document";
      edge: DocumentGraphEdgeModel;
      highlighted: boolean;
      dimmed: boolean;
    }
  | {
      kind: "database";
      reference: DocumentGraphDatabaseReference;
      highlighted: boolean;
      dimmed: boolean;
    };

export type GraphFlowProps = {
  graph: DocumentGraphViewModel;
  selection: DocumentGraphSelection | null;
  focusDocId?: string;
  compact?: boolean;
  colorBy?: GraphColorBy;
  nodeDisplayMode?: GraphNodeDisplayMode;
  nodeTagsByDocId?: ReadonlyMap<string, readonly GraphNodeTagInfo[]>;
  onSelect: (selection: DocumentGraphSelection | null) => void;
  onOpenDocument: (docId: string, workspaceId: string) => void;
  onOpenDatabase: (databaseId: string) => void;
  labels: {
    redacted: string;
    deleted: string;
    document: string;
    database: string;
    edgeCount: (count: number) => string;
    zoomIn?: string;
    zoomOut?: string;
    fitView?: string;
  };
};

// React Flow measures its direct parent. These constants describe renderer
// geometry and z-index layering, not route chrome or a parallel visual system.
const CANVAS_CONTAINER_STYLE: CSSProperties = { overflow: "hidden" };
const ZOOM_BAR_STYLE: CSSProperties = { zIndex: 4 };
const HANDLE_STYLE: CSSProperties = { opacity: 0 };
const NODE_CARD_STYLE: CSSProperties = { width: "11.5rem" };
const COMPACT_NODE_CARD_STYLE: CSSProperties = { width: "10.25rem" };
const DOT_NODE_STYLE: CSSProperties = { width: "8rem" };
const FIT_VIEW_OPTIONS = { maxZoom: 1.05, padding: 0.12 } as const;
const PRO_OPTIONS = { hideAttribution: true } as const;

const TYPE_COLOR_ROLES: readonly TagColorRole[] = [
  "tag.blue",
  "tag.teal",
  "tag.purple",
  "tag.green",
  "tag.orange",
  "tag.magenta",
  "tag.yellow",
  "tag.red",
];

const NODE_TYPES = {
  myoxusDocument: GraphDocumentNode,
  myoxusDatabase: GraphDatabaseNode,
};

const EDGE_TYPES = {
  myoxusRelationship: GraphRelationshipEdge,
};

export function DocumentGraphFlow(props: GraphFlowProps) {
  return (
    <ReactFlowProvider>
      <DocumentGraphFlowInner {...props} />
    </ReactFlowProvider>
  );
}

function DocumentGraphFlowInner({
  colorBy = "none",
  compact = false,
  focusDocId,
  graph,
  labels,
  nodeDisplayMode = "auto",
  nodeTagsByDocId,
  onOpenDatabase,
  onOpenDocument,
  onSelect,
  selection,
}: GraphFlowProps) {
  const t = useI18n();
  const reactFlow = useReactFlow();
  const [hoveredNodeId, setHoveredNodeId] = useState<string | null>(null);
  const draggedPositionsRef = useRef<Map<string, GraphPosition>>(new Map());
  const lastLayoutSignatureRef = useRef<string>("");

  const focusedNodeKey = useMemo(() => {
    if (!focusDocId) return undefined;
    const match = graph.nodes.find((node) => node.docId === focusDocId);
    return match ? documentNodeId(match.key) : undefined;
  }, [focusDocId, graph.nodes]);

  const rawStructure = useMemo(() => buildGraphStructure(graph), [graph]);

  const preferredCenterId = useMemo(() => {
    if (focusedNodeKey) return focusedNodeKey;
    if (selection) {
      return selection.kind === "document"
        ? documentNodeId(selection.id)
        : databaseNodeId(selection.id);
    }
    return highestDegreeNodeId(rawStructure.nodeIds, rawStructure.edges);
  }, [focusedNodeKey, rawStructure, selection]);

  const layoutMode = compact ? "focus" : "force";
  const effectiveDisplayMode: "cards" | "dots" = compact
    ? "cards"
    : nodeDisplayMode === "dots"
      ? "dots"
      : nodeDisplayMode === "cards"
        ? "cards"
        : rawStructure.layoutNodes.length > GRAPH_AUTO_DOT_THRESHOLD
          ? "dots"
          : "cards";

  const layoutSignature = useMemo(() => {
    const nodePart = [...rawStructure.nodeIds].sort().join(",");
    const edgePart = rawStructure.edges
      .map((edge) => `${edge.source}>${edge.target}`)
      .sort()
      .join(",");
    return `${layoutMode}|${effectiveDisplayMode}|${focusedNodeKey ?? ""}|${nodePart}|${edgePart}`;
  }, [effectiveDisplayMode, focusedNodeKey, layoutMode, rawStructure]);

  const baseLayout = useMemo(() => {
    return layoutDocumentGraph(
      rawStructure.layoutNodes,
      rawStructure.edges.map(({ source, target }) => ({ source, target })),
      preferredCenterId,
      {
        mode: layoutMode,
        compactNodes: effectiveDisplayMode === "dots",
      },
    );
  }, [effectiveDisplayMode, layoutMode, preferredCenterId, rawStructure]);

  if (lastLayoutSignatureRef.current !== layoutSignature) {
    lastLayoutSignatureRef.current = layoutSignature;
    draggedPositionsRef.current.clear();
  }

  const computedNodes = useMemo(
    () =>
      buildFlowNodes({
        graph,
        baseLayout,
        draggedPositions: draggedPositionsRef.current,
        adjacency: rawStructure.adjacency,
        selection,
        focusedNodeKey,
        hoveredNodeId,
        colorBy,
        compact,
        displayMode: effectiveDisplayMode,
        nodeTagsByDocId,
        labels,
      }),
    [
      baseLayout,
      colorBy,
      compact,
      effectiveDisplayMode,
      focusedNodeKey,
      graph,
      hoveredNodeId,
      labels,
      nodeTagsByDocId,
      rawStructure.adjacency,
      selection,
    ],
  );

  const [nodes, setNodes, onNodesChange] =
    useNodesState<Node<GraphNodeData>>(computedNodes);

  useEffect(() => {
    setNodes(computedNodes);
  }, [computedNodes, setNodes]);

  useEffect(() => {
    if (nodes.length === 0) return;
    const frame = requestAnimationFrame(() => {
      void reactFlow.fitView(FIT_VIEW_OPTIONS);
    });
    return () => cancelAnimationFrame(frame);
  }, [layoutSignature, reactFlow, nodes.length]);

  const edges = useMemo(() => {
    const positionById = new Map<string, GraphPosition>();
    for (const node of nodes) {
      positionById.set(node.id, node.position);
    }
    return rawStructure.edges.map((edge) => {
      const source =
        positionById.get(edge.source) ?? baseLayout.get(edge.source);
      const target =
        positionById.get(edge.target) ?? baseLayout.get(edge.target);
      const horizontal =
        Math.abs((source?.x ?? 0) - (target?.x ?? 0)) >=
        Math.abs((source?.y ?? 0) - (target?.y ?? 0));
      const pointsRight = (source?.x ?? 0) <= (target?.x ?? 0);
      const pointsDown = (source?.y ?? 0) <= (target?.y ?? 0);
      const highlighted =
        hoveredNodeId !== null &&
        (edge.source === hoveredNodeId || edge.target === hoveredNodeId);
      const dimmed = hoveredNodeId !== null && !highlighted;
      return {
        ...edge,
        data: edge.data ? { ...edge.data, highlighted, dimmed } : edge.data,
        sourceHandle: horizontal
          ? pointsRight
            ? "source-right"
            : "source-left"
          : pointsDown
            ? "source-bottom"
            : "source-top",
        targetHandle: horizontal
          ? pointsRight
            ? "target-left"
            : "target-right"
          : pointsDown
            ? "target-top"
            : "target-bottom",
      };
    });
  }, [baseLayout, hoveredNodeId, nodes, rawStructure.edges]);

  const handleNodeClick = useCallback(
    (_: unknown, node: Node<GraphNodeData>) => {
      onSelect(node.data.selection);
      if (!compact) return;
      if (node.data.kind === "document") {
        if (
          node.data.node.docId &&
          !node.data.node.redacted &&
          !node.data.node.deleted &&
          node.data.node.docId !== focusDocId
        ) {
          onOpenDocument(node.data.node.docId, node.data.node.workspaceId);
        }
      } else {
        onOpenDatabase(node.data.database.id);
      }
    },
    [compact, focusDocId, onOpenDatabase, onOpenDocument, onSelect],
  );

  const handleNodeDoubleClick = useCallback(
    (_: unknown, node: Node<GraphNodeData>) => {
      if (node.data.kind === "document") {
        if (node.data.node.docId && !node.data.node.redacted) {
          onOpenDocument(node.data.node.docId, node.data.node.workspaceId);
        }
      } else {
        onOpenDatabase(node.data.database.id);
      }
    },
    [onOpenDatabase, onOpenDocument],
  );

  const handleNodeDragStop = useCallback(
    (_: unknown, node: Node<GraphNodeData>) => {
      draggedPositionsRef.current.set(node.id, node.position);
    },
    [],
  );

  const handleNodeMouseEnter = useCallback(
    (_: unknown, node: Node<GraphNodeData>) => {
      setHoveredNodeId(node.id);
    },
    [],
  );

  const handleNodeMouseLeave = useCallback(() => {
    setHoveredNodeId(null);
  }, []);

  const zoomInLabel =
    labels.zoomIn ?? t["com.myoxus.documentGraph.visual.zoom-in"]();
  const zoomOutLabel =
    labels.zoomOut ?? t["com.myoxus.documentGraph.visual.zoom-out"]();
  const fitViewLabel =
    labels.fitView ?? t["com.myoxus.documentGraph.visual.fit"]();

  const canvas = (
    <Box
      display="flex"
      flex="1 1 auto"
      mih={compact ? "18rem" : "31rem"}
      miw={0}
      pos="relative"
      style={CANVAS_CONTAINER_STYLE}
      data-myoxus-ui-role="document-graph-visual-canvas"
    >
      <ReactFlow
        nodes={nodes}
        edges={edges}
        nodeTypes={NODE_TYPES}
        edgeTypes={EDGE_TYPES}
        onNodesChange={onNodesChange}
        onNodeDragStop={handleNodeDragStop}
        onNodeMouseEnter={handleNodeMouseEnter}
        onNodeMouseLeave={handleNodeMouseLeave}
        fitView
        fitViewOptions={FIT_VIEW_OPTIONS}
        minZoom={0.15}
        maxZoom={2}
        nodesDraggable
        nodesConnectable={false}
        elementsSelectable
        onNodeClick={handleNodeClick}
        onNodeDoubleClick={handleNodeDoubleClick}
        proOptions={PRO_OPTIONS}
      />
      <Box pos="absolute" right="sm" bottom="sm" style={ZOOM_BAR_STYLE}>
        <IconButtonGroup>
          <IconButton
            size="sm"
            icon={<ZoomUpIcon />}
            aria-label={zoomInLabel}
            tooltip={zoomInLabel}
            onClick={() => void reactFlow.zoomIn()}
            data-testid="document-graph-zoom-in"
          />
          <IconButton
            size="sm"
            icon={<ZoomDownIcon />}
            aria-label={zoomOutLabel}
            tooltip={zoomOutLabel}
            onClick={() => void reactFlow.zoomOut()}
            data-testid="document-graph-zoom-out"
          />
          <IconButton
            size="sm"
            icon={<ResetIcon />}
            aria-label={fitViewLabel}
            tooltip={fitViewLabel}
            onClick={() => void reactFlow.fitView(FIT_VIEW_OPTIONS)}
            data-testid="document-graph-fit-view"
          />
        </IconButtonGroup>
      </Box>
    </Box>
  );

  if (compact) {
    return (
      <Box
        display="flex"
        flex="1 1 auto"
        miw={0}
        data-myoxus-ui-role="document-graph-visual"
      >
        {canvas}
      </Box>
    );
  }

  return (
    <Card
      component="section"
      display="flex"
      flexDirection="column"
      fullHeight
      overflow="hidden"
      padding="md"
      withBorder={false}
      data-myoxus-ui-role="document-graph-visual"
    >
      {canvas}
    </Card>
  );
}

function GraphDocumentNode({ data }: { data: DocumentNodeData }) {
  const node = data.node;
  const highlighted = data.selected || data.isFocused;
  const previewDisabled =
    !node.docId || node.redacted || node.deleted || data.isFocused;
  const primaryColor = useThemeValue("primaryColor");
  const secondaryColor = useThemeValue("textSecondaryColor");

  if (data.displayMode === "dots") {
    const dotRole = resolveDocumentDotRole(data);
    const dotSize = highlighted
      ? "var(--mantine-spacing-lg)"
      : data.relationDegree >= 4
        ? "var(--mantine-spacing-md)"
        : "var(--mantine-spacing-sm)";
    return (
      <DocumentHoverPreview
        pageId={node.docId ?? ""}
        title={node.label}
        disabled={previewDisabled}
        openDelay={350}
      >
        <Box
          opacity={data.dimmed ? 0.2 : 1}
          data-myoxus-ui-role="document-graph-document-node-dot"
        >
          <GraphNodeHandles />
          <Stack align="center">
            <ColorSwatch
              tagColorRole={dotRole ?? undefined}
              color={
                dotRole
                  ? undefined
                  : highlighted || data.relationDegree > 0
                    ? primaryColor
                    : secondaryColor
              }
              outlineColor={highlighted ? primaryColor : undefined}
              shape="circle"
              size={dotSize}
            />
            <MyoxusText
              typographySlot="caption"
              tone={highlighted ? "primary" : "secondary"}
              truncate
              maw="100%"
            >
              {node.label}
            </MyoxusText>
          </Stack>
        </Box>
      </DocumentHoverPreview>
    );
  }

  const primaryBadge = renderDocumentColorBadge(data, highlighted);

  return (
    <DocumentHoverPreview
      pageId={node.docId ?? ""}
      title={node.label}
      disabled={previewDisabled}
      openDelay={450}
    >
      <Box opacity={data.dimmed ? 0.25 : 1}>
        <SelectableCardRow
          appearance="card"
          density="compact"
          selected={highlighted}
          data-myoxus-ui-role="document-graph-document-node"
        >
          <GraphNodeHandles />
          <Stack>
            <Group justify="space-between" wrap="nowrap">
              {primaryBadge}
              <Group wrap="nowrap">
                {data.colorBy === "tag" && data.extraTagCount > 0 ? (
                  <Badge tone="neutral">{`+${data.extraTagCount}`}</Badge>
                ) : null}
                {node.redacted ? (
                  <Badge tone="warning">{data.labels.redacted}</Badge>
                ) : null}
                {node.deleted ? (
                  <Badge tone="error">{data.labels.deleted}</Badge>
                ) : null}
              </Group>
            </Group>
            <MyoxusText typographySlot="body-small" lineClamp={2}>
              {node.label}
            </MyoxusText>
            <Group wrap="nowrap">
              <LinkIcon />
              <MyoxusText tone="secondary" typographySlot="caption">
                {data.relationCount}
              </MyoxusText>
            </Group>
          </Stack>
        </SelectableCardRow>
      </Box>
    </DocumentHoverPreview>
  );
}

function renderDocumentColorBadge(
  data: DocumentNodeData,
  highlighted: boolean,
) {
  const { colorBy, labels, node, primaryTag } = data;
  if (colorBy === "tag" && primaryTag) {
    return (
      <Badge tagColorRole={primaryTag.color} truncate>
        {primaryTag.name}
      </Badge>
    );
  }
  if (colorBy === "status" && node.status) {
    return (
      <Badge tone={statusBadgeTone(node.status)} truncate>
        {node.status}
      </Badge>
    );
  }
  if (colorBy === "type") {
    const label = node.documentType || labels.document;
    return (
      <Badge tagColorRole={stableTagColorRole(label)} truncate>
        {label}
      </Badge>
    );
  }
  return (
    <Badge tone={highlighted ? "info" : "neutral"} truncate>
      {node.documentType || labels.document}
    </Badge>
  );
}

function GraphDatabaseNode({ data }: { data: DatabaseNodeData }) {
  if (data.displayMode === "dots") {
    return (
      <Box
        opacity={data.dimmed ? 0.2 : 1}
        data-myoxus-ui-role="document-graph-database-node-dot"
      >
        <GraphNodeHandles />
        <Stack align="center">
          <DatabaseIcon />
          <MyoxusText
            typographySlot="caption"
            tone={data.selected ? "primary" : "secondary"}
            truncate
            maw="100%"
          >
            {data.database.title}
          </MyoxusText>
        </Stack>
      </Box>
    );
  }

  return (
    <Box opacity={data.dimmed ? 0.25 : 1}>
      <SelectableCardRow
        appearance="card"
        density="compact"
        selected={data.selected}
        data-myoxus-ui-role="document-graph-database-node"
      >
        <GraphNodeHandles />
        <Stack>
          <Group justify="space-between" wrap="nowrap">
            <Badge tone={data.selected ? "info" : "neutral"} truncate>
              {data.databaseLabel}
            </Badge>
            <DatabaseIcon />
          </Group>
          <MyoxusText typographySlot="body-small" lineClamp={2}>
            {data.database.title}
          </MyoxusText>
          <Group wrap="nowrap">
            <LinkIcon />
            <MyoxusText tone="secondary" typographySlot="caption">
              {data.relationCount}
            </MyoxusText>
          </Group>
        </Stack>
      </SelectableCardRow>
    </Box>
  );
}

function GraphNodeHandles() {
  return (
    <>
      <GraphNodeHandle
        id="target-left"
        type="target"
        position={Position.Left}
      />
      <GraphNodeHandle
        id="target-right"
        type="target"
        position={Position.Right}
      />
      <GraphNodeHandle
        id="source-left"
        type="source"
        position={Position.Left}
      />
      <GraphNodeHandle
        id="source-right"
        type="source"
        position={Position.Right}
      />
      <GraphNodeHandle id="target-top" type="target" position={Position.Top} />
      <GraphNodeHandle
        id="target-bottom"
        type="target"
        position={Position.Bottom}
      />
      <GraphNodeHandle id="source-top" type="source" position={Position.Top} />
      <GraphNodeHandle
        id="source-bottom"
        type="source"
        position={Position.Bottom}
      />
    </>
  );
}

function GraphNodeHandle({
  id,
  position,
  type,
}: {
  id: string;
  position: Position;
  type: "source" | "target";
}) {
  return (
    <Handle id={id} type={type} position={position} style={HANDLE_STYLE} />
  );
}

function GraphRelationshipEdge({
  id,
  sourceX,
  sourceY,
  targetX,
  targetY,
  sourcePosition,
  targetPosition,
  data,
}: EdgeProps<Edge<GraphEdgeData>>) {
  const defaultStroke = useThemeValue("borderColor");
  const activeStroke = useThemeValue("primaryColor");
  const [path] = getBezierPath({
    sourceX,
    sourceY,
    targetX,
    targetY,
    sourcePosition,
    targetPosition,
  });
  const edgeStyle = useMemo<CSSProperties>(
    () => ({
      stroke: data?.highlighted ? activeStroke : defaultStroke,
      strokeWidth: data?.highlighted ? 2 : 1,
      strokeOpacity: data?.dimmed ? 0.16 : data?.highlighted ? 1 : 0.72,
      strokeDasharray: data?.kind === "database" ? "8 8" : undefined,
    }),
    [activeStroke, data?.dimmed, data?.highlighted, data?.kind, defaultStroke],
  );
  return <BaseEdge id={id} path={path} style={edgeStyle} />;
}

function buildGraphStructure(graph: DocumentGraphViewModel) {
  const documentNodeIds = new Set(
    graph.nodes.map((node) => documentNodeId(node.key)),
  );
  const documentEdges: Edge<GraphEdgeData>[] = graph.edges
    .filter(
      (edge) =>
        documentNodeIds.has(documentNodeId(edge.sourceKey)) &&
        documentNodeIds.has(documentNodeId(edge.targetKey)),
    )
    .map((edge, index) => ({
      id: `document:${edge.sourceDocId}:${edge.rawTargetDocId}:${edge.linkKind}:${index}`,
      source: documentNodeId(edge.sourceKey),
      target: documentNodeId(edge.targetKey),
      type: "myoxusRelationship",
      data: { kind: "document", edge, highlighted: false, dimmed: false },
      animated:
        edge.staleState === "Queued" || edge.staleState === "Extracting",
    }));
  const databaseEdges: Edge<GraphEdgeData>[] = graph.databaseReferences
    .filter((reference) =>
      documentNodeIds.has(
        documentNodeId(
          documentGraphTargetKey(
            reference.targetWorkspaceId,
            reference.targetDocId,
            reference.rawTargetDocId,
          ),
        ),
      ),
    )
    .map((reference, index) => ({
      id: `database:${reference.databaseId}:${reference.rowId}:${reference.fieldId ?? "content"}:${reference.rawTargetDocId}:${index}`,
      source: databaseNodeId(reference.databaseId),
      target: documentNodeId(
        documentGraphTargetKey(
          reference.targetWorkspaceId,
          reference.targetDocId,
          reference.rawTargetDocId,
        ),
      ),
      type: "myoxusRelationship",
      data: { kind: "database", reference, highlighted: false, dimmed: false },
    }));
  const edges = [...documentEdges, ...databaseEdges];
  const layoutNodes = [
    ...graph.nodes.map((node) => ({
      id: documentNodeId(node.key),
      kind: "document" as const,
    })),
    ...graph.databases.map((database) => ({
      id: databaseNodeId(database.id),
      kind: "database" as const,
    })),
  ];
  const nodeIds = layoutNodes.map((node) => node.id);
  const adjacency = new Map<string, Set<string>>(
    nodeIds.map((id) => [id, new Set<string>()]),
  );
  for (const edge of edges) {
    adjacency.get(edge.source)?.add(edge.target);
    adjacency.get(edge.target)?.add(edge.source);
  }
  return { edges, layoutNodes, nodeIds, adjacency };
}

function buildFlowNodes({
  adjacency,
  baseLayout,
  colorBy,
  compact,
  displayMode,
  draggedPositions,
  focusedNodeKey,
  graph,
  hoveredNodeId,
  labels,
  nodeTagsByDocId,
  selection,
}: {
  graph: DocumentGraphViewModel;
  baseLayout: Map<string, GraphPosition>;
  draggedPositions: Map<string, GraphPosition>;
  adjacency: Map<string, Set<string>>;
  selection: DocumentGraphSelection | null;
  focusedNodeKey: string | undefined;
  hoveredNodeId: string | null;
  colorBy: GraphColorBy;
  compact: boolean;
  displayMode: "cards" | "dots";
  nodeTagsByDocId: ReadonlyMap<string, readonly GraphNodeTagInfo[]> | undefined;
  labels: GraphFlowProps["labels"];
}): Node<GraphNodeData>[] {
  const hoveredNeighbors = hoveredNodeId
    ? adjacency.get(hoveredNodeId)
    : undefined;
  const nodeStyle =
    displayMode === "dots"
      ? DOT_NODE_STYLE
      : compact
        ? COMPACT_NODE_CARD_STYLE
        : NODE_CARD_STYLE;

  const nodes: Node<GraphNodeData>[] = graph.nodes.map((node) => {
    const id = documentNodeId(node.key);
    const relationCount =
      graph.edges.filter(
        (edge) => edge.sourceKey === node.key || edge.targetKey === node.key,
      ).length +
      graph.databaseReferences.filter(
        (reference) =>
          documentGraphTargetKey(
            reference.targetWorkspaceId,
            reference.targetDocId,
            reference.rawTargetDocId,
          ) === node.key,
      ).length;
    const tags = node.docId ? (nodeTagsByDocId?.get(node.docId) ?? []) : [];
    const dimmed =
      hoveredNodeId !== null &&
      id !== hoveredNodeId &&
      !(hoveredNeighbors?.has(id) ?? false);
    return {
      id,
      type: "myoxusDocument",
      data: {
        kind: "document",
        node,
        selection: { kind: "document", id: node.key },
        selected: selection?.kind === "document" && selection.id === node.key,
        isFocused: focusedNodeKey === id,
        dimmed,
        colorBy,
        displayMode,
        primaryTag: tags[0] ?? null,
        extraTagCount: Math.max(0, tags.length - 1),
        relationDegree: relationCount,
        relationCount: labels.edgeCount(relationCount),
        labels,
      },
      position: draggedPositions.get(id) ??
        baseLayout.get(id) ?? { x: 0, y: 0 },
      style: nodeStyle,
    };
  });

  nodes.push(
    ...graph.databases.map((database, index) => {
      const id = databaseNodeId(database.id);
      const dimmed =
        hoveredNodeId !== null &&
        id !== hoveredNodeId &&
        !(hoveredNeighbors?.has(id) ?? false);
      return {
        id,
        type: "myoxusDatabase",
        data: {
          kind: "database" as const,
          database,
          selection: { kind: "database" as const, id: database.id },
          selected:
            selection?.kind === "database" && selection.id === database.id,
          dimmed,
          displayMode,
          databaseLabel: labels.database,
          relationCount: labels.edgeCount(database.references.length),
        },
        position: draggedPositions.get(id) ??
          baseLayout.get(id) ?? {
            x: 0,
            y: index * 140,
          },
        style: nodeStyle,
      };
    }),
  );

  return nodes;
}

function highestDegreeNodeId(nodeIds: string[], edges: Edge<GraphEdgeData>[]) {
  const degree = new Map(nodeIds.map((id) => [id, 0]));
  for (const edge of edges) {
    degree.set(edge.source, (degree.get(edge.source) ?? 0) + 1);
    degree.set(edge.target, (degree.get(edge.target) ?? 0) + 1);
  }
  return [...nodeIds].sort(
    (left, right) =>
      (degree.get(right) ?? 0) - (degree.get(left) ?? 0) ||
      left.localeCompare(right),
  )[0];
}

function statusBadgeTone(
  status: string,
): "success" | "warning" | "info" | "error" | "neutral" {
  const normalized = status.trim().toLowerCase();
  if (
    normalized.includes("publish") ||
    normalized.includes("approv") ||
    normalized.includes("done") ||
    normalized.includes("active") ||
    normalized.includes("ready")
  ) {
    return "success";
  }
  if (
    normalized.includes("review") ||
    normalized.includes("draft") ||
    normalized.includes("pending") ||
    normalized.includes("wip")
  ) {
    return "warning";
  }
  if (
    normalized.includes("archiv") ||
    normalized.includes("deprecat") ||
    normalized.includes("reject")
  ) {
    return "error";
  }
  return "info";
}

function resolveDocumentDotRole(data: DocumentNodeData): TagColorRole | null {
  const { colorBy, labels, node, primaryTag } = data;
  if (colorBy === "tag" && primaryTag) {
    return primaryTag.color;
  }
  if (colorBy === "status" && node.status) {
    const tone = statusBadgeTone(node.status);
    if (tone === "success") return "tag.green";
    if (tone === "warning") return "tag.yellow";
    if (tone === "error") return "tag.red";
    if (tone === "info") return "tag.blue";
  }
  if (colorBy === "type") {
    return stableTagColorRole(node.documentType || labels.document);
  }
  return null;
}

function stableTagColorRole(value: string): TagColorRole {
  let hash = 0;
  for (let i = 0; i < value.length; i += 1) {
    hash = (hash * 31 + value.charCodeAt(i)) >>> 0;
  }
  return TYPE_COLOR_ROLES[hash % TYPE_COLOR_ROLES.length] ?? "tag.blue";
}

const documentNodeId = (id: string) => `document:${id}`;
const databaseNodeId = (id: string) => `database:${id}`;
