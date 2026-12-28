// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import "@xyflow/react/dist/base.css";

import { DocumentHoverPreview } from "@myoxus/core/components/myoxus/reference-link/document-hover-preview";
import { useI18n } from "@myoxus/i18n";
import {
  DatabaseIcon,
  LinkIcon,
  LocateIcon,
  MapPanelIcon,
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
  MyoxusText,
  Paper,
  SelectableCardRow,
  Stack,
  type TagColorRole,
  useResolvedDomTheme,
} from "@myoxus/ui-facade";
import {
  Background,
  BackgroundVariant,
  BaseEdge,
  type Edge,
  type EdgeProps,
  getBezierPath,
  Handle,
  MarkerType,
  MiniMap,
  type Node,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useNodesInitialized,
  useNodesState,
  useReactFlow,
  useViewportStore,
} from "@xyflow/react";
import {
  type CSSProperties,
  type ReactElement,
  type RefObject,
  useCallback,
  useEffect,
  useLayoutEffect,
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
import {
  computeGraphFramingTarget,
  computeGraphOverviewLabelScale,
  GRAPH_MIN_ZOOM,
  type GraphDotLabelCandidate,
  type GraphPosition,
  layoutDocumentGraph,
  selectVisibleDotLabelIds,
} from "./graph-layout";

export type GraphColorBy = "none" | "tag" | "status" | "type";

export type GraphNodeDisplayMode = "auto" | "cards" | "dots";

export type GraphLayoutMode = "focus" | "force";

export const GRAPH_AUTO_DOT_THRESHOLD = 40;
export const GRAPH_LOD_LABEL_ZOOM_THRESHOLD = 0.55;
export const GRAPH_LANDMARK_LABEL_LIMIT = 12;

const SEARCH_FOCUS_MIN_ZOOM = 0.95;
const CAMERA_TRANSITION_MS = 300;
const EDGE_OPACITY_LIGHT = 0.32;
const EDGE_OPACITY_DARK = 0.38;
const DIMMED_ELEMENT_OPACITY = 0.18;
const DATABASE_DOT_RADIUS = 10;

const PRIMARY_COLOR_VAR = "var(--myoxus-primary-color)";
const SECONDARY_TEXT_COLOR_VAR = "var(--myoxus-text-secondary-color)";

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
  isHovered: boolean;
  mountHoverPreview: boolean;
  isLandmark: boolean;
  isActiveNeighbor: boolean;
  showLabel: boolean;
  compact: boolean;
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
  isHovered: boolean;
  isLandmark: boolean;
  isActiveNeighbor: boolean;
  showLabel: boolean;
  compact: boolean;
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
      baseOpacity: number;
      isDotEdge: boolean;
      isSelfLoop: boolean;
      targetDotRadius: number;
    }
  | {
      kind: "database";
      reference: DocumentGraphDatabaseReference;
      highlighted: boolean;
      dimmed: boolean;
      baseOpacity: number;
      isDotEdge: boolean;
      isSelfLoop: boolean;
      targetDotRadius: number;
    };

export type GraphFlowProps = {
  graph: DocumentGraphViewModel;
  selection: DocumentGraphSelection | null;
  focusDocId?: string;
  compact?: boolean;
  layoutMode?: GraphLayoutMode;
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
    centerFocus?: string;
    minimap?: string;
  };
};

// React Flow measures its direct parent. These constants describe renderer
// geometry, theme-variable canvas projection, and z-index layering rather than
// a parallel visual system.
const CANVAS_CONTAINER_STYLE: CSSProperties = { overflow: "hidden" };
const CANVAS_FLOW_STYLE = {
  "--xy-background-color": "var(--myoxus-background-primary-color)",
} as CSSProperties;
const ZOOM_BAR_STYLE: CSSProperties = { zIndex: 5 };
const ZOOM_PERCENT_STYLE: CSSProperties = {
  alignItems: "center",
  justifyContent: "center",
  minWidth: "2.75rem",
  fontVariantNumeric: "tabular-nums",
};
const MINIMAP_WIDTH_REM = 10;
const MINIMAP_HEIGHT_REM = 6.875;
const DEFAULT_ROOT_FONT_SIZE = 16;

function resolveRootFontSize(): number {
  if (typeof window === "undefined") return DEFAULT_ROOT_FONT_SIZE;
  const parsed = Number.parseFloat(
    window.getComputedStyle(document.documentElement).fontSize,
  );
  return Number.isFinite(parsed) && parsed > 0
    ? parsed
    : DEFAULT_ROOT_FONT_SIZE;
}

const MINIMAP_STYLE: CSSProperties = {
  marginBottom: "3.5rem",
  borderRadius: "var(--mantine-radius-sm)",
  border: "1px solid var(--myoxus-border-color)",
  overflow: "hidden",
};
const HANDLE_STYLE: CSSProperties = { opacity: 0, pointerEvents: "none" };
const DOT_CENTER_HANDLE_STYLE: CSSProperties = {
  opacity: 0,
  pointerEvents: "none",
  width: 0,
  height: 0,
  minWidth: 0,
  minHeight: 0,
  border: 0,
  top: "50%",
  left: "50%",
  right: "auto",
  bottom: "auto",
  transform: "translate(-50%, -50%)",
};
const NODE_CARD_STYLE: CSSProperties = { width: "11.5rem" };
const COMPACT_NODE_CARD_STYLE: CSSProperties = { width: "10.25rem" };
const DOT_NODE_STYLE: CSSProperties = {
  width: "1.75rem",
  height: "1.75rem",
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
};
const DOT_HIT_TARGET_STYLE: CSSProperties = {
  width: "1.75rem",
  height: "1.75rem",
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
  position: "relative",
};
const LAZY_HOVER_DOT_WRAPPER_STYLE: CSSProperties = {
  width: "100%",
  height: "100%",
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
};
const LAZY_HOVER_CARD_WRAPPER_STYLE: CSSProperties = {
  width: "100%",
};
const DOT_LABEL_CAPSULE_STYLE: CSSProperties = {
  position: "absolute",
  top: "calc(100% + var(--mantine-spacing-xs))",
  left: "50%",
  transform:
    "translateX(-50%) scale(var(--myoxus-graph-overview-label-scale, 1))",
  transformOrigin: "top center",
  maxWidth: "11.5rem",
  whiteSpace: "nowrap",
  pointerEvents: "none",
  backgroundColor:
    "color-mix(in srgb, var(--myoxus-background-primary-color) 92%, transparent)",
  border: "1px solid var(--myoxus-border-color)",
  borderRadius: "var(--mantine-radius-sm)",
};
const COMPACT_DOT_LABEL_CAPSULE_STYLE: CSSProperties = {
  ...DOT_LABEL_CAPSULE_STYLE,
  maxWidth: "8.5rem",
};
const DOT_LABEL_CAPSULE_ACTIVE_STYLE: CSSProperties = {
  ...DOT_LABEL_CAPSULE_STYLE,
  borderColor: PRIMARY_COLOR_VAR,
};
const COMPACT_DOT_LABEL_CAPSULE_ACTIVE_STYLE: CSSProperties = {
  ...COMPACT_DOT_LABEL_CAPSULE_STYLE,
  borderColor: PRIMARY_COLOR_VAR,
};
const FIT_VIEW_OPTIONS = { maxZoom: 1.05, padding: 0.16 } as const;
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

/**
 * Scales dot node diameters smoothly by sqrt(degree) from 8 px (degree 0) up
 * to 22 px (degree >= 31) so structurally central hubs stand out universally.
 */
export function computeGraphDotDiameter(relationDegree: number): number {
  return Math.min(
    22,
    Math.round(8 + 2.5 * Math.sqrt(Math.max(0, relationDegree))),
  );
}

/**
 * Deterministically ranks the top hub nodes (both documents and databases)
 * whose labels stay visible even at overview zoom (< 0.55).
 */
export function selectLandmarkNodeIds(
  graph: DocumentGraphViewModel,
  degreeByNodeId: ReadonlyMap<string, number>,
  limit = GRAPH_LANDMARK_LABEL_LIMIT,
): Set<string> {
  const candidates: Array<{
    id: string;
    key: string;
    label: string;
    degree: number;
  }> = [
    ...graph.nodes.map((node) => {
      const id = documentNodeId(node.key);
      return {
        id,
        key: node.key,
        label: node.label,
        degree: degreeByNodeId.get(id) ?? 0,
      };
    }),
    ...graph.databases.map((database) => {
      const id = databaseNodeId(database.id);
      return {
        id,
        key: database.id,
        label: database.title,
        degree: degreeByNodeId.get(id) ?? 0,
      };
    }),
  ];

  candidates.sort(
    (left, right) =>
      right.degree - left.degree ||
      left.label.localeCompare(right.label) ||
      left.key.localeCompare(right.key),
  );

  return new Set(candidates.slice(0, limit).map((item) => item.id));
}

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
  layoutMode: layoutModeProp,
  nodeDisplayMode = "auto",
  nodeTagsByDocId,
  onOpenDatabase,
  onOpenDocument,
  onSelect,
  selection,
}: GraphFlowProps) {
  const t = useI18n();
  const reactFlow = useReactFlow();
  // Subscribe to resolved theme once at the canvas root (avoiding per-node
  // MutationObservers) while projecting active server theme tokens via CSS vars.
  const resolvedTheme = useResolvedDomTheme();
  const baseEdgeOpacity =
    resolvedTheme === "dark" ? EDGE_OPACITY_DARK : EDGE_OPACITY_LIGHT;

  const canvasContainerRef = useRef<HTMLDivElement | null>(null);
  const [flowInitialized, setFlowInitialized] = useState(false);
  const nodesInitialized = useNodesInitialized();
  const [hoveredNodeId, setHoveredNodeId] = useState<string | null>(null);
  const [activePreviewNodeId, setActivePreviewNodeId] = useState<string | null>(
    null,
  );
  const [showMiniMap, setShowMiniMap] = useState(false);
  const draggedPositionsRef = useRef<Map<string, GraphPosition>>(new Map());
  const lastLayoutSignatureRef = useRef<string>("");
  const lastFramedSignatureRef = useRef<string>("");
  const lastCanvasClickSelectionKeyRef = useRef<string | null>(null);
  const lastCenteredSelectionKeyRef = useRef<string | null>(null);
  const pendingCameraFrameRef = useRef<number | null>(null);

  const focusedNodeKey = useMemo(() => {
    if (!focusDocId) return undefined;
    const match =
      graph.nodes.find(
        (node) =>
          node.docId === focusDocId &&
          (!graph.workspaceId ||
            !node.workspaceId ||
            node.workspaceId === graph.workspaceId),
      ) ?? graph.nodes.find((node) => node.docId === focusDocId);
    return match ? documentNodeId(match.key) : undefined;
  }, [focusDocId, graph.nodes, graph.workspaceId]);

  const selectedNodeId = useMemo(
    () => (selection ? selectionNodeId(selection) : undefined),
    [selection],
  );

  const rawStructure = useMemo(() => buildGraphStructure(graph), [graph]);

  // Overview center intentionally ignores selection so picking a node never
  // re-runs the force-directed layout simulation.
  const preferredCenterId = useMemo(() => {
    if (focusedNodeKey) return focusedNodeKey;
    return highestDegreeNodeId(rawStructure.nodeIds, rawStructure.degreeById);
  }, [focusedNodeKey, rawStructure]);

  const layoutMode: GraphLayoutMode =
    layoutModeProp ?? (compact ? "focus" : "force");
  // Narrow right-rail Local Graph always uses compact dots so 2..24-node
  // neighborhoods stay readable at >= 0.65 default zoom without cramped cards.
  const effectiveDisplayMode: "cards" | "dots" = compact
    ? "dots"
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
    return `${layoutMode}|${effectiveDisplayMode}|${compact ? "compact" : "full"}|${focusedNodeKey ?? ""}|${nodePart}|${edgePart}`;
  }, [compact, effectiveDisplayMode, focusedNodeKey, layoutMode, rawStructure]);

  const layoutEdges = useMemo(
    () =>
      rawStructure.edges.map(({ source, target }) => ({
        source,
        target,
      })),
    [rawStructure.edges],
  );

  const baseLayout = useMemo(() => {
    return layoutDocumentGraph(
      rawStructure.layoutNodes,
      layoutEdges,
      preferredCenterId,
      {
        mode: layoutMode,
        compactNodes: effectiveDisplayMode === "dots",
        compactSurface: compact,
      },
    );
  }, [
    compact,
    effectiveDisplayMode,
    layoutEdges,
    layoutMode,
    preferredCenterId,
    rawStructure.layoutNodes,
  ]);

  const landmarkNodeIds = useMemo(
    () => selectLandmarkNodeIds(graph, rawStructure.degreeById),
    [graph, rawStructure.degreeById],
  );

  if (lastLayoutSignatureRef.current !== layoutSignature) {
    lastLayoutSignatureRef.current = layoutSignature;
    draggedPositionsRef.current.clear();
  }

  useEffect(() => {
    setHoveredNodeId(null);
    setActivePreviewNodeId(null);
  }, [layoutSignature]);

  const cancelPendingCameraFrame = useCallback(() => {
    if (pendingCameraFrameRef.current !== null) {
      cancelAnimationFrame(pendingCameraFrameRef.current);
      pendingCameraFrameRef.current = null;
    }
  }, []);

  const getNodeCenter = useCallback(
    (nodeId: string): GraphPosition | null => {
      const pos =
        draggedPositionsRef.current.get(nodeId) ?? baseLayout.get(nodeId);
      if (!pos) return null;
      const measured = reactFlow.getNode(nodeId)?.measured;
      const fallbackWidth =
        effectiveDisplayMode === "dots" ? 28 : compact ? 164 : 184;
      const fallbackHeight =
        effectiveDisplayMode === "dots" ? 28 : compact ? 96 : 104;
      const width = measured?.width ?? fallbackWidth;
      const height = measured?.height ?? fallbackHeight;
      return {
        x: pos.x + width / 2,
        y: pos.y + height / 2,
      };
    },
    [baseLayout, compact, effectiveDisplayMode, reactFlow],
  );

  // Keep latest framing inputs and node-center resolver in refs so camera
  // effects trigger strictly on genuine layoutSignature / selection changes.
  const framingInputsRef = useRef({
    layoutMode,
    layoutNodes: rawStructure.layoutNodes,
    layoutEdges,
    baseLayout,
    effectiveDisplayMode,
    preferredCenterId,
  });
  framingInputsRef.current = {
    layoutMode,
    layoutNodes: rawStructure.layoutNodes,
    layoutEdges,
    baseLayout,
    effectiveDisplayMode,
    preferredCenterId,
  };

  const getNodeCenterRef = useRef(getNodeCenter);
  getNodeCenterRef.current = getNodeCenter;

  const activeHighlightNodeId = hoveredNodeId ?? selectedNodeId ?? null;
  // Quantize zoom in 0.1 increments so panning never triggers label culling
  // re-renders while zooming progressively reveals non-overlapping labels.
  const quantizedZoom = useViewportStore((state) =>
    Math.max(GRAPH_MIN_ZOOM, Math.round(state.transform[2] * 10) / 10),
  );

  const computedNodes = useMemo(
    () =>
      buildFlowNodes({
        graph,
        baseLayout,
        draggedPositions: draggedPositionsRef.current,
        adjacency: rawStructure.adjacency,
        degreeById: rawStructure.degreeById,
        landmarkNodeIds,
        selection,
        selectedNodeId,
        focusedNodeKey,
        hoveredNodeId,
        activePreviewNodeId,
        activeHighlightNodeId,
        colorBy,
        compact,
        displayMode: effectiveDisplayMode,
        quantizedZoom,
        nodeTagsByDocId,
        labels,
      }),
    [
      activeHighlightNodeId,
      activePreviewNodeId,
      baseLayout,
      colorBy,
      compact,
      effectiveDisplayMode,
      focusedNodeKey,
      graph,
      hoveredNodeId,
      labels,
      landmarkNodeIds,
      nodeTagsByDocId,
      quantizedZoom,
      rawStructure.adjacency,
      rawStructure.degreeById,
      selectedNodeId,
      selection,
    ],
  );

  const [nodes, setNodes, onNodesChange] =
    useNodesState<Node<GraphNodeData>>(computedNodes);
  const [appliedLayoutSignature, setAppliedLayoutSignature] =
    useState(layoutSignature);

  const handleNodesChange = useCallback(
    (changes: Parameters<typeof onNodesChange>[0]) => {
      for (const change of changes) {
        if (change.type === "position" && change.position) {
          draggedPositionsRef.current.set(change.id, change.position);
        }
      }
      onNodesChange(changes);
    },
    [onNodesChange],
  );

  useEffect(() => {
    setNodes(computedNodes);
    setAppliedLayoutSignature(layoutSignature);
  }, [computedNodes, layoutSignature, setNodes]);

  // Camera Effect A: frame layout once initialized + measured for the current
  // layoutSignature (using primary-cluster framing for large overview graphs
  // instead of <ReactFlow fitView>, whose internal fitViewQueued flag would
  // overwrite setCenter).
  useEffect(() => {
    if (
      !flowInitialized ||
      !nodesInitialized ||
      appliedLayoutSignature !== layoutSignature
    ) {
      return;
    }
    if (lastFramedSignatureRef.current === layoutSignature) return;
    const {
      baseLayout: currentLayout,
      effectiveDisplayMode: currentDisplayMode,
      layoutEdges: currentLayoutEdges,
      layoutMode: currentLayoutMode,
      layoutNodes: currentLayoutNodes,
      preferredCenterId: currentPreferredCenterId,
    } = framingInputsRef.current;
    if (currentLayoutNodes.length === 0) return;

    cancelPendingCameraFrame();
    pendingCameraFrameRef.current = requestAnimationFrame(() => {
      pendingCameraFrameRef.current = null;
      lastFramedSignatureRef.current = layoutSignature;
      if (currentLayoutMode === "force") {
        const rect = canvasContainerRef.current?.getBoundingClientRect();
        if (rect && rect.width > 0 && rect.height > 0) {
          const framing = computeGraphFramingTarget(
            currentLayoutNodes,
            currentLayoutEdges,
            currentLayout,
            { width: rect.width, height: rect.height },
            {
              compactNodes: currentDisplayMode === "dots",
              padding: FIT_VIEW_OPTIONS.padding,
              maxZoom: FIT_VIEW_OPTIONS.maxZoom,
              minZoom: GRAPH_MIN_ZOOM,
              preferredCenterId: currentPreferredCenterId,
            },
          );
          if (framing.mode === "primary-cluster") {
            const centerX = framing.bounds.x + framing.bounds.width / 2;
            const centerY = framing.bounds.y + framing.bounds.height / 2;
            void reactFlow.setCenter(centerX, centerY, {
              zoom: framing.estimatedTargetZoom,
              duration: 0,
            });
            return;
          }
        }
      }
      void reactFlow.fitView(FIT_VIEW_OPTIONS);
    });
    return cancelPendingCameraFrame;
  }, [
    appliedLayoutSignature,
    cancelPendingCameraFrame,
    flowInitialized,
    layoutSignature,
    nodesInitialized,
    reactFlow,
  ]);

  // Camera Effect B: smoothly pan/zoom on external selection changes (Search
  // picker, Details panel) while skipping direct canvas clicks and letting
  // Camera Effect A frame Focused Ego Mode entries and 1/2/3-hop expansions.
  useEffect(() => {
    if (!selection) {
      lastCanvasClickSelectionKeyRef.current = null;
      lastCenteredSelectionKeyRef.current = null;
      return;
    }
    if (
      !flowInitialized ||
      !nodesInitialized ||
      appliedLayoutSignature !== layoutSignature
    ) {
      return;
    }

    const key = selectionKey(selection);
    if (lastCanvasClickSelectionKeyRef.current === key) {
      lastCanvasClickSelectionKeyRef.current = null;
      lastCenteredSelectionKeyRef.current = key;
      return;
    }
    if (lastCenteredSelectionKeyRef.current === key) {
      return;
    }

    const targetId = selectionNodeId(selection);
    // Whenever Camera Effect A has not framed the current layoutSignature yet
    // (initial entry, remounts, scope/depth/direction/filter changes), yield to
    // Effect A if this selection was already active or targets the focus node
    // so Effect B never crops newly loaded rings or overviews.
    if (
      lastFramedSignatureRef.current !== layoutSignature &&
      (lastCenteredSelectionKeyRef.current === null ||
        (layoutMode === "focus" && targetId === focusedNodeKey))
    ) {
      lastCenteredSelectionKeyRef.current = key;
      return;
    }

    cancelPendingCameraFrame();
    pendingCameraFrameRef.current = requestAnimationFrame(() => {
      pendingCameraFrameRef.current = null;
      lastCenteredSelectionKeyRef.current = key;
      lastFramedSignatureRef.current = layoutSignature;
      const center = getNodeCenterRef.current(targetId);
      if (!center) return;
      const currentZoom = reactFlow.getViewport().zoom;
      void reactFlow.setCenter(center.x, center.y, {
        zoom: Math.max(currentZoom, SEARCH_FOCUS_MIN_ZOOM),
        duration: CAMERA_TRANSITION_MS,
      });
    });
    return cancelPendingCameraFrame;
  }, [
    appliedLayoutSignature,
    cancelPendingCameraFrame,
    flowInitialized,
    focusedNodeKey,
    layoutMode,
    layoutSignature,
    nodesInitialized,
    reactFlow,
    selection,
  ]);

  const dotRadiusById = useMemo(() => {
    const radii = new Map<string, number>();
    for (const node of graph.nodes) {
      const id = documentNodeId(node.key);
      const degree = rawStructure.degreeById.get(id) ?? 0;
      const diameter =
        focusedNodeKey === id
          ? Math.max(18, computeGraphDotDiameter(degree))
          : computeGraphDotDiameter(degree);
      radii.set(id, diameter / 2);
    }
    for (const database of graph.databases) {
      radii.set(databaseNodeId(database.id), DATABASE_DOT_RADIUS);
    }
    return radii;
  }, [focusedNodeKey, graph.databases, graph.nodes, rawStructure.degreeById]);

  const edges = useMemo(() => {
    const positionById = new Map<string, GraphPosition>();
    for (const node of nodes) {
      positionById.set(node.id, node.position);
    }
    const useDotHandles = effectiveDisplayMode === "dots";
    return rawStructure.edges.map((edge) => {
      const highlighted =
        activeHighlightNodeId !== null &&
        (edge.source === activeHighlightNodeId ||
          edge.target === activeHighlightNodeId);
      const dimmed = activeHighlightNodeId !== null && !highlighted;
      const markerEnd = highlighted
        ? {
            type: MarkerType.ArrowClosed,
            color: PRIMARY_COLOR_VAR,
            width: 16,
            height: 16,
          }
        : undefined;
      const targetDotRadius = dotRadiusById.get(edge.target) ?? 8;
      const isSelfLoop = edge.source === edge.target;

      if (useDotHandles) {
        return {
          ...edge,
          data: edge.data
            ? {
                ...edge.data,
                highlighted,
                dimmed,
                baseOpacity: baseEdgeOpacity,
                isDotEdge: true,
                isSelfLoop,
                targetDotRadius,
              }
            : edge.data,
          markerEnd,
          zIndex: highlighted ? 10 : 0,
          sourceHandle: "dot-source",
          targetHandle: "dot-target",
        };
      }

      const source =
        positionById.get(edge.source) ?? baseLayout.get(edge.source);
      const target =
        positionById.get(edge.target) ?? baseLayout.get(edge.target);
      const horizontal =
        Math.abs((source?.x ?? 0) - (target?.x ?? 0)) >=
        Math.abs((source?.y ?? 0) - (target?.y ?? 0));
      const pointsRight = (source?.x ?? 0) <= (target?.x ?? 0);
      const pointsDown = (source?.y ?? 0) <= (target?.y ?? 0);
      return {
        ...edge,
        data: edge.data
          ? {
              ...edge.data,
              highlighted,
              dimmed,
              baseOpacity: baseEdgeOpacity,
              isDotEdge: false,
              isSelfLoop,
              targetDotRadius,
            }
          : edge.data,
        markerEnd,
        zIndex: highlighted ? 10 : 0,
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
  }, [
    activeHighlightNodeId,
    baseEdgeOpacity,
    baseLayout,
    dotRadiusById,
    effectiveDisplayMode,
    nodes,
    rawStructure.edges,
  ]);

  const handleInit = useCallback(() => {
    setFlowInitialized(true);
  }, []);

  const handleNodeClick = useCallback(
    (_: unknown, node: Node<GraphNodeData>) => {
      lastCanvasClickSelectionKeyRef.current = selectionKey(
        node.data.selection,
      );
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

  const handlePaneClick = useCallback(() => {
    if (selection) {
      onSelect(null);
    }
  }, [onSelect, selection]);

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
      if (node.data.kind === "document") {
        setActivePreviewNodeId(node.id);
      }
    },
    [],
  );

  const handleNodeMouseLeave = useCallback(() => {
    setHoveredNodeId(null);
  }, []);

  const handleZoomIn = useCallback(() => {
    cancelPendingCameraFrame();
    void reactFlow.zoomIn({ duration: 180 });
  }, [cancelPendingCameraFrame, reactFlow]);

  const handleZoomOut = useCallback(() => {
    cancelPendingCameraFrame();
    void reactFlow.zoomOut({ duration: 180 });
  }, [cancelPendingCameraFrame, reactFlow]);

  const handleFitView = useCallback(() => {
    cancelPendingCameraFrame();
    void reactFlow.fitView({ ...FIT_VIEW_OPTIONS, duration: 240 });
  }, [cancelPendingCameraFrame, reactFlow]);

  const handleCenterFocus = useCallback(() => {
    const targetId = focusedNodeKey ?? selectedNodeId ?? preferredCenterId;
    if (!targetId) {
      handleFitView();
      return;
    }
    const center = getNodeCenter(targetId);
    if (!center) {
      handleFitView();
      return;
    }
    cancelPendingCameraFrame();
    const currentZoom = reactFlow.getViewport().zoom;
    void reactFlow.setCenter(center.x, center.y, {
      zoom: Math.max(currentZoom, SEARCH_FOCUS_MIN_ZOOM),
      duration: CAMERA_TRANSITION_MS,
    });
  }, [
    cancelPendingCameraFrame,
    focusedNodeKey,
    getNodeCenter,
    handleFitView,
    preferredCenterId,
    reactFlow,
    selectedNodeId,
  ]);

  const handleToggleMiniMap = useCallback(() => {
    setShowMiniMap((prev) => !prev);
  }, []);

  const resolveMiniMapNodeColor = useCallback((node: Node<GraphNodeData>) => {
    if (
      node.data.selected ||
      (node.data.kind === "document" && node.data.isFocused) ||
      node.data.isLandmark
    ) {
      return PRIMARY_COLOR_VAR;
    }
    return SECONDARY_TEXT_COLOR_VAR;
  }, []);

  const zoomInLabel =
    labels.zoomIn ?? t["com.myoxus.documentGraph.visual.zoom-in"]();
  const zoomOutLabel =
    labels.zoomOut ?? t["com.myoxus.documentGraph.visual.zoom-out"]();
  const fitViewLabel =
    labels.fitView ?? t["com.myoxus.documentGraph.visual.fit"]();
  const centerFocusLabel =
    labels.centerFocus ?? t["com.myoxus.documentGraph.visual.center-focus"]();
  const minimapLabel =
    labels.minimap ?? t["com.myoxus.documentGraph.visual.minimap"]();
  const showMiniMapToggle = !compact;

  const canvas = (
    <Box
      ref={canvasContainerRef}
      display="flex"
      flex="1 1 auto"
      h="100%"
      mih={compact ? "24rem" : "31rem"}
      miw={0}
      pos="relative"
      style={CANVAS_CONTAINER_STYLE}
      data-myoxus-ui-role="document-graph-visual-canvas"
    >
      <GraphOverviewLabelScaleSync
        containerRef={canvasContainerRef}
        compact={compact}
      />
      <ReactFlow
        nodes={nodes}
        edges={edges}
        nodeTypes={NODE_TYPES}
        edgeTypes={EDGE_TYPES}
        onInit={handleInit}
        onNodesChange={handleNodesChange}
        onNodeDragStop={handleNodeDragStop}
        onNodeMouseEnter={handleNodeMouseEnter}
        onNodeMouseLeave={handleNodeMouseLeave}
        onPaneClick={handlePaneClick}
        minZoom={GRAPH_MIN_ZOOM}
        maxZoom={2}
        nodesDraggable
        nodesConnectable={false}
        elementsSelectable
        onNodeClick={handleNodeClick}
        onNodeDoubleClick={handleNodeDoubleClick}
        proOptions={PRO_OPTIONS}
        style={CANVAS_FLOW_STYLE}
      >
        <Background
          variant={BackgroundVariant.Dots}
          gap={24}
          size={1.25}
          color="var(--myoxus-border-color)"
        />
        {showMiniMapToggle && showMiniMap ? (
          <MiniMap
            width={Math.round(MINIMAP_WIDTH_REM * resolveRootFontSize())}
            height={Math.round(MINIMAP_HEIGHT_REM * resolveRootFontSize())}
            position="bottom-right"
            pannable
            zoomable
            ariaLabel={minimapLabel}
            bgColor="var(--myoxus-background-secondary-color)"
            maskColor="color-mix(in srgb, var(--myoxus-background-primary-color) 72%, transparent)"
            maskStrokeColor={PRIMARY_COLOR_VAR}
            nodeColor={resolveMiniMapNodeColor}
            style={MINIMAP_STYLE}
          />
        ) : null}
      </ReactFlow>
      <Box
        pos="absolute"
        right="var(--mantine-spacing-sm)"
        bottom="var(--mantine-spacing-sm)"
        style={ZOOM_BAR_STYLE}
      >
        <Paper withBorder radius="md" p={2} shadow="xs">
          <Group gap={2} wrap="nowrap">
            <IconButton
              size="sm"
              icon={<ZoomDownIcon />}
              aria-label={zoomOutLabel}
              tooltip={zoomOutLabel}
              onClick={handleZoomOut}
              data-testid="document-graph-zoom-out"
            />
            <GraphZoomPercentBadge />
            <IconButton
              size="sm"
              icon={<ZoomUpIcon />}
              aria-label={zoomInLabel}
              tooltip={zoomInLabel}
              onClick={handleZoomIn}
              data-testid="document-graph-zoom-in"
            />
            <IconButton
              size="sm"
              icon={<ResetIcon />}
              aria-label={fitViewLabel}
              tooltip={fitViewLabel}
              onClick={handleFitView}
              data-testid="document-graph-fit-view"
            />
            <IconButton
              size="sm"
              icon={<LocateIcon />}
              aria-label={centerFocusLabel}
              tooltip={centerFocusLabel}
              onClick={handleCenterFocus}
              data-testid="document-graph-center-focus"
            />
            {showMiniMapToggle && minimapLabel ? (
              <IconButton
                size="sm"
                icon={<MapPanelIcon />}
                variant={showMiniMap ? "primary" : undefined}
                aria-label={minimapLabel}
                aria-pressed={showMiniMap}
                tooltip={minimapLabel}
                onClick={handleToggleMiniMap}
                data-testid="document-graph-minimap-toggle"
              />
            ) : null}
          </Group>
        </Paper>
      </Box>
    </Box>
  );

  if (compact) {
    return (
      <Box
        display="flex"
        flex="1 1 auto"
        h="100%"
        mih="24rem"
        miw={0}
        style={CANVAS_CONTAINER_STYLE}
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

/**
 * Keeps overview landmark label capsules screen-space legible at zoom < 0.55
 * via a single canvas-level CSS variable without re-rendering individual nodes.
 */
function GraphOverviewLabelScaleSync({
  containerRef,
  compact,
}: {
  containerRef: RefObject<HTMLDivElement | null>;
  compact: boolean;
}) {
  const scale = useViewportStore((state) =>
    computeGraphOverviewLabelScale(state.transform[2], compact),
  );

  useLayoutEffect(() => {
    containerRef.current?.style.setProperty(
      "--myoxus-graph-overview-label-scale",
      String(scale),
    );
  }, [containerRef, scale]);

  return null;
}

function GraphZoomPercentBadge() {
  const zoomPercent = useViewportStore((state) =>
    Math.round(state.transform[2] * 100),
  );
  return (
    <Box
      px="xs"
      display="flex"
      style={ZOOM_PERCENT_STYLE}
      data-testid="document-graph-zoom-percent"
    >
      <MyoxusText typographySlot="caption" tone="secondary">
        {`${zoomPercent}%`}
      </MyoxusText>
    </Box>
  );
}

function GraphDotLabel({
  label,
  visible,
  highlighted,
  emphasized,
  compact,
}: {
  label: string;
  visible: boolean;
  highlighted: boolean;
  emphasized: boolean;
  compact: boolean;
}) {
  if (!visible) {
    return null;
  }
  const capsuleStyle = compact
    ? highlighted
      ? COMPACT_DOT_LABEL_CAPSULE_ACTIVE_STYLE
      : COMPACT_DOT_LABEL_CAPSULE_STYLE
    : highlighted
      ? DOT_LABEL_CAPSULE_ACTIVE_STYLE
      : DOT_LABEL_CAPSULE_STYLE;
  return (
    <Box
      px="xs"
      py={2}
      style={capsuleStyle}
      data-myoxus-ui-role="document-graph-node-label"
    >
      <MyoxusText
        typographySlot={highlighted || emphasized ? "dense-label" : "caption"}
        tone={highlighted ? "primary" : "secondary"}
        truncate
      >
        {label}
      </MyoxusText>
    </Box>
  );
}

function LazyDocumentHoverPreview({
  pageId,
  title,
  openDelay,
  activeHover,
  centered = false,
  children,
}: {
  pageId: string;
  title: string;
  openDelay: number;
  activeHover: boolean;
  centered?: boolean;
  children: ReactElement;
}) {
  const wrapperRef = useRef<HTMLDivElement | null>(null);
  const mountedWhileHoveredRef = useRef(activeHover);

  useEffect(() => {
    if (!mountedWhileHoveredRef.current) return;
    // DocumentHoverPreview mounts lazily after the browser's native mouseenter
    // has already fired; dispatch a non-bubbling mouseenter once on mount so
    // Floating UI's useHover listener starts openDelay immediately.
    wrapperRef.current?.dispatchEvent(
      new MouseEvent("mouseenter", { bubbles: false }),
    );
  }, []);

  return (
    <DocumentHoverPreview pageId={pageId} title={title} openDelay={openDelay}>
      <Box
        ref={wrapperRef}
        style={
          centered
            ? LAZY_HOVER_DOT_WRAPPER_STYLE
            : LAZY_HOVER_CARD_WRAPPER_STYLE
        }
      >
        {children}
      </Box>
    </DocumentHoverPreview>
  );
}

function GraphDocumentNode({ data }: { data: DocumentNodeData }) {
  const node = data.node;
  const highlighted = data.selected || data.isFocused || data.isHovered;
  const previewDisabled =
    !node.docId || node.redacted || node.deleted || data.isFocused;

  if (data.displayMode === "dots") {
    const dotRole = resolveDocumentDotRole(data);
    const dotSize = data.isFocused
      ? Math.max(18, computeGraphDotDiameter(data.relationDegree))
      : computeGraphDotDiameter(data.relationDegree);

    const swatch = (
      <ColorSwatch
        tagColorRole={dotRole ?? undefined}
        color={
          dotRole
            ? undefined
            : highlighted || data.relationDegree > 0
              ? PRIMARY_COLOR_VAR
              : SECONDARY_TEXT_COLOR_VAR
        }
        outlineColor={highlighted ? PRIMARY_COLOR_VAR : undefined}
        shape="circle"
        size={dotSize}
      />
    );

    // Keep handles and GraphDotLabel as stable siblings outside the lazy
    // hover-preview boundary so hovering never unmounts/remounts handles.
    return (
      <Box
        opacity={data.dimmed ? DIMMED_ELEMENT_OPACITY : 1}
        style={DOT_HIT_TARGET_STYLE}
        data-myoxus-ui-role="document-graph-document-node-dot"
      >
        <GraphDotHandles />
        {data.mountHoverPreview && !previewDisabled && node.docId ? (
          <LazyDocumentHoverPreview
            pageId={node.docId}
            title={node.label}
            openDelay={350}
            activeHover={data.isHovered}
            centered
          >
            {swatch}
          </LazyDocumentHoverPreview>
        ) : (
          swatch
        )}
        <GraphDotLabel
          label={node.label}
          visible={data.showLabel}
          highlighted={highlighted}
          emphasized={data.isLandmark}
          compact={data.compact}
        />
      </Box>
    );
  }

  const primaryBadge = renderDocumentColorBadge(data, highlighted);
  const cardSurface = (
    <SelectableCardRow
      appearance="card"
      density="compact"
      selected={highlighted}
      data-myoxus-ui-role="document-graph-document-node"
    >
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
  );

  return (
    <Box opacity={data.dimmed ? DIMMED_ELEMENT_OPACITY : 1} pos="relative">
      <GraphCardHandles />
      {data.mountHoverPreview && !previewDisabled && node.docId ? (
        <LazyDocumentHoverPreview
          pageId={node.docId}
          title={node.label}
          openDelay={450}
          activeHover={data.isHovered}
        >
          {cardSurface}
        </LazyDocumentHoverPreview>
      ) : (
        cardSurface
      )}
    </Box>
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
  const highlighted = data.selected || data.isHovered;

  if (data.displayMode === "dots") {
    return (
      <Box
        opacity={data.dimmed ? DIMMED_ELEMENT_OPACITY : 1}
        style={DOT_HIT_TARGET_STYLE}
        data-myoxus-ui-role="document-graph-database-node-dot"
      >
        <GraphDotHandles />
        <Box
          style={{
            color: highlighted ? PRIMARY_COLOR_VAR : undefined,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <DatabaseIcon />
        </Box>
        <GraphDotLabel
          label={data.database.title}
          visible={data.showLabel}
          highlighted={highlighted}
          emphasized={data.isLandmark}
          compact={data.compact}
        />
      </Box>
    );
  }

  return (
    <Box opacity={data.dimmed ? DIMMED_ELEMENT_OPACITY : 1} pos="relative">
      <GraphCardHandles />
      <SelectableCardRow
        appearance="card"
        density="compact"
        selected={highlighted}
        data-myoxus-ui-role="document-graph-database-node"
      >
        <Stack>
          <Group justify="space-between" wrap="nowrap">
            <Badge tone={highlighted ? "info" : "neutral"} truncate>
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

function GraphDotHandles() {
  return (
    <>
      <Handle
        id="dot-target"
        type="target"
        position={Position.Left}
        style={DOT_CENTER_HANDLE_STYLE}
      />
      <Handle
        id="dot-source"
        type="source"
        position={Position.Right}
        style={DOT_CENTER_HANDLE_STYLE}
      />
    </>
  );
}

function GraphCardHandles() {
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

function buildDotEdgePath(
  sourceX: number,
  sourceY: number,
  targetX: number,
  targetY: number,
  targetDotRadius: number,
  isSelfLoop: boolean,
): string {
  const dx = targetX - sourceX;
  const dy = targetY - sourceY;
  const dist = Math.hypot(dx, dy);
  if (isSelfLoop || dist < 1) {
    const startOffset = Math.max(6, targetDotRadius);
    const loopRadius = Math.max(14, targetDotRadius + 8);
    const sx = sourceX + startOffset * 0.6;
    const sy = sourceY - startOffset * 0.8;
    const ex = sourceX + startOffset + 4;
    const ey = sourceY;
    return `M ${sx} ${sy} A ${loopRadius} ${loopRadius} 0 1 1 ${ex} ${ey}`;
  }
  const ux = dx / dist;
  const uy = dy / dist;
  // End on the target circle's outer perimeter so directional arrows remain
  // visible outside the node circle and always orient along true travel direction.
  const inset = Math.min(dist * 0.45, targetDotRadius + 4);
  const endX = targetX - ux * inset;
  const endY = targetY - uy * inset;

  if (dist <= 48) {
    return `M ${sourceX} ${sourceY} L ${endX} ${endY}`;
  }
  // Gentle directional perpendicular bow separates bidirectional edge pairs
  // cleanly without creating backwards S-loops.
  const bow = Math.min(18, dist * 0.08);
  const ctrlX = (sourceX + endX) / 2 - uy * bow;
  const ctrlY = (sourceY + endY) / 2 + ux * bow;
  return `M ${sourceX} ${sourceY} Q ${ctrlX} ${ctrlY} ${endX} ${endY}`;
}

function GraphRelationshipEdge({
  id,
  sourceX,
  sourceY,
  targetX,
  targetY,
  sourcePosition,
  targetPosition,
  markerEnd,
  data,
}: EdgeProps<Edge<GraphEdgeData>>) {
  const path = data?.isDotEdge
    ? buildDotEdgePath(
        sourceX,
        sourceY,
        targetX,
        targetY,
        data.targetDotRadius,
        data.isSelfLoop,
      )
    : getBezierPath({
        sourceX,
        sourceY,
        targetX,
        targetY,
        sourcePosition,
        targetPosition,
      })[0];

  const baseOpacity = data?.baseOpacity ?? EDGE_OPACITY_LIGHT;
  const edgeStyle = useMemo<CSSProperties>(
    () => ({
      stroke: data?.highlighted ? PRIMARY_COLOR_VAR : SECONDARY_TEXT_COLOR_VAR,
      strokeWidth: data?.highlighted ? 2 : 1,
      strokeOpacity: data?.dimmed
        ? DIMMED_ELEMENT_OPACITY
        : data?.highlighted
          ? 1
          : baseOpacity,
      strokeDasharray: data?.kind === "database" ? "8 8" : undefined,
    }),
    [baseOpacity, data?.dimmed, data?.highlighted, data?.kind],
  );
  return (
    <BaseEdge id={id} path={path} markerEnd={markerEnd} style={edgeStyle} />
  );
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
      data: {
        kind: "document",
        edge,
        highlighted: false,
        dimmed: false,
        baseOpacity: EDGE_OPACITY_LIGHT,
        isDotEdge: false,
        isSelfLoop: edge.sourceKey === edge.targetKey,
        targetDotRadius: 8,
      },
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
      data: {
        kind: "database",
        reference,
        highlighted: false,
        dimmed: false,
        baseOpacity: EDGE_OPACITY_LIGHT,
        isDotEdge: false,
        isSelfLoop: false,
        targetDotRadius: 8,
      },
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
  const degreeById = new Map<string, number>(nodeIds.map((id) => [id, 0]));
  for (const edge of edges) {
    adjacency.get(edge.source)?.add(edge.target);
    adjacency.get(edge.target)?.add(edge.source);
    degreeById.set(edge.source, (degreeById.get(edge.source) ?? 0) + 1);
    if (edge.source !== edge.target) {
      degreeById.set(edge.target, (degreeById.get(edge.target) ?? 0) + 1);
    }
  }
  return { edges, layoutNodes, nodeIds, adjacency, degreeById };
}

function buildFlowNodes({
  activeHighlightNodeId,
  activePreviewNodeId,
  adjacency,
  baseLayout,
  colorBy,
  compact,
  degreeById,
  displayMode,
  quantizedZoom,
  draggedPositions,
  focusedNodeKey,
  graph,
  hoveredNodeId,
  labels,
  landmarkNodeIds,
  nodeTagsByDocId,
  selectedNodeId,
  selection,
}: {
  graph: DocumentGraphViewModel;
  baseLayout: Map<string, GraphPosition>;
  draggedPositions: Map<string, GraphPosition>;
  adjacency: Map<string, Set<string>>;
  degreeById: Map<string, number>;
  landmarkNodeIds: ReadonlySet<string>;
  selection: DocumentGraphSelection | null;
  selectedNodeId: string | undefined;
  focusedNodeKey: string | undefined;
  hoveredNodeId: string | null;
  activePreviewNodeId: string | null;
  activeHighlightNodeId: string | null;
  colorBy: GraphColorBy;
  compact: boolean;
  displayMode: "cards" | "dots";
  quantizedZoom: number;
  nodeTagsByDocId: ReadonlyMap<string, readonly GraphNodeTagInfo[]> | undefined;
  labels: GraphFlowProps["labels"];
}): Node<GraphNodeData>[] {
  const activeHighlightNeighbors = activeHighlightNodeId
    ? adjacency.get(activeHighlightNodeId)
    : undefined;
  const labelAnchorIds = [focusedNodeKey, selectedNodeId, hoveredNodeId].filter(
    (id): id is string => Boolean(id),
  );
  const activeLabelNeighborIds = new Set<string>();
  for (const anchorId of labelAnchorIds) {
    for (const neighborId of adjacency.get(anchorId) ?? []) {
      activeLabelNeighborIds.add(neighborId);
    }
  }

  const visibleDotLabelIds = (() => {
    if (displayMode !== "dots") return new Set<string>();
    const candidates: GraphDotLabelCandidate[] = [];
    for (const node of graph.nodes) {
      const id = documentNodeId(node.key);
      const relationDegree = degreeById.get(id) ?? 0;
      const selected =
        selection?.kind === "document" && selection.id === node.key;
      const isFocused = focusedNodeKey === id;
      const isHovered = hoveredNodeId === id;
      const isLandmark = landmarkNodeIds.has(id);
      const isActiveNeighbor = activeLabelNeighborIds.has(id);
      const position = draggedPositions.get(id) ??
        baseLayout.get(id) ?? { x: 0, y: 0 };
      const priority = isHovered
        ? 4_000
        : isFocused || selected
          ? 3_000 + relationDegree
          : isLandmark
            ? 2_000 + relationDegree
            : isActiveNeighbor
              ? 1_000 + relationDegree
              : relationDegree;
      candidates.push({
        id,
        position,
        label: node.label,
        priority,
        eligibleAtAnyZoom:
          isHovered || isFocused || selected || isLandmark || isActiveNeighbor,
        alwaysKeep: isHovered || isFocused || selected,
      });
    }
    for (const [index, database] of graph.databases.entries()) {
      const id = databaseNodeId(database.id);
      const relationDegree = degreeById.get(id) ?? database.references.length;
      const selected =
        selection?.kind === "database" && selection.id === database.id;
      const isHovered = hoveredNodeId === id;
      const isLandmark = landmarkNodeIds.has(id);
      const isActiveNeighbor = activeLabelNeighborIds.has(id);
      const position = draggedPositions.get(id) ??
        baseLayout.get(id) ?? { x: 0, y: index * 140 };
      const priority = isHovered
        ? 4_000
        : selected
          ? 3_000 + relationDegree
          : isLandmark
            ? 2_000 + relationDegree
            : isActiveNeighbor
              ? 1_000 + relationDegree
              : relationDegree;
      candidates.push({
        id,
        position,
        label: database.title,
        priority,
        eligibleAtAnyZoom:
          isHovered || selected || isLandmark || isActiveNeighbor,
        alwaysKeep: isHovered || selected,
      });
    }
    return selectVisibleDotLabelIds(candidates, {
      zoom: quantizedZoom,
      compact,
      lodZoomThreshold: GRAPH_LOD_LABEL_ZOOM_THRESHOLD,
    });
  })();

  const nodeStyle =
    displayMode === "dots"
      ? DOT_NODE_STYLE
      : compact
        ? COMPACT_NODE_CARD_STYLE
        : NODE_CARD_STYLE;

  const nodes: Node<GraphNodeData>[] = graph.nodes.map((node) => {
    const id = documentNodeId(node.key);
    const relationDegree = degreeById.get(id) ?? 0;
    const tags = node.docId ? (nodeTagsByDocId?.get(node.docId) ?? []) : [];
    const selected =
      selection?.kind === "document" && selection.id === node.key;
    const isFocused = focusedNodeKey === id;
    const isHovered = hoveredNodeId === id;
    const isLandmark = landmarkNodeIds.has(id);
    const dimmed =
      activeHighlightNodeId !== null &&
      id !== activeHighlightNodeId &&
      !(activeHighlightNeighbors?.has(id) ?? false);
    return {
      id,
      type: "myoxusDocument",
      zIndex: isHovered ? 30 : selected || isFocused ? 20 : isLandmark ? 10 : 1,
      data: {
        kind: "document",
        node,
        selection: { kind: "document", id: node.key },
        selected,
        isFocused,
        isHovered,
        mountHoverPreview: activePreviewNodeId === id,
        isLandmark,
        isActiveNeighbor: activeLabelNeighborIds.has(id),
        showLabel: visibleDotLabelIds.has(id),
        compact,
        dimmed,
        colorBy,
        displayMode,
        primaryTag: tags[0] ?? null,
        extraTagCount: Math.max(0, tags.length - 1),
        relationDegree,
        relationCount: labels.edgeCount(relationDegree),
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
      const relationDegree = degreeById.get(id) ?? database.references.length;
      const selected =
        selection?.kind === "database" && selection.id === database.id;
      const isHovered = hoveredNodeId === id;
      const isLandmark = landmarkNodeIds.has(id);
      const dimmed =
        activeHighlightNodeId !== null &&
        id !== activeHighlightNodeId &&
        !(activeHighlightNeighbors?.has(id) ?? false);
      return {
        id,
        type: "myoxusDatabase",
        zIndex: isHovered ? 30 : selected ? 20 : isLandmark ? 10 : 1,
        data: {
          kind: "database" as const,
          database,
          selection: { kind: "database" as const, id: database.id },
          selected,
          isHovered,
          isLandmark,
          isActiveNeighbor: activeLabelNeighborIds.has(id),
          showLabel: visibleDotLabelIds.has(id),
          compact,
          dimmed,
          displayMode,
          databaseLabel: labels.database,
          relationCount: labels.edgeCount(relationDegree),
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

function highestDegreeNodeId(
  nodeIds: string[],
  degreeById: ReadonlyMap<string, number>,
) {
  return [...nodeIds].sort(
    (left, right) =>
      (degreeById.get(right) ?? 0) - (degreeById.get(left) ?? 0) ||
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
const selectionNodeId = (selection: DocumentGraphSelection) =>
  selection.kind === "document"
    ? documentNodeId(selection.id)
    : databaseNodeId(selection.id);
const selectionKey = (selection: DocumentGraphSelection) =>
  `${selection.kind}:${selection.id}`;
