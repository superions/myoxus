import { useI18n } from "@myoxus/i18n";
import { Badge, Tooltip } from "@myoxus/ui-facade";

export type TemplateStatus =
  "Active" | "Disabled" | "Archived" | "ACTIVE" | "DISABLED" | "ARCHIVED";
export type TemplateSource = "Bundle" | "Builtin";
export type TemplateRevisionState =
  | "DRAFT"
  | "VALIDATED"
  | "PUBLISHED"
  | "DEPRECATED"
  | "ARCHIVED"
  | "Draft"
  | "Validated"
  | "Published"
  | "Deprecated"
  | "Archived";
export type TemplateSelectionMode =
  "PUBLISHED" | "PINNED_REVISION" | "Published" | "PinnedRevision";
export type TemplateProvisioningMode =
  | "SEED_ONCE"
  | "MANAGED_UNTIL_LOCAL_EDIT"
  | "MANUAL_UPDATE"
  | "SeedOnce"
  | "ManagedUntilLocalEdit"
  | "ManualUpdate";
export type TemplateJobState =
  "PENDING" | "RUNNING" | "COMPLETED" | "FAILED" | "CANCELLED";
export type TemplateJobKind = "IMPORT" | "RECONCILE";
export type TemplateInstanceState =
  "OK" | "UPDATE_AVAILABLE" | "DETACHED" | "RETIRED" | "ERROR";

export function TemplateSourceBadge({
  source,
}: {
  source: TemplateSource | string;
}) {
  const i18n = useI18n();
  if (templateSourceKind(source) === "builtin") {
    return <Badge tone="warning">{templateSourceLabel(i18n, source)}</Badge>;
  }
  return <Badge tone="info">{templateSourceLabel(i18n, source)}</Badge>;
}

export function TemplateKindBadge({
  kind,
}: {
  kind: "presentation" | "diagram" | "document";
}) {
  const i18n = useI18n();
  if (kind === "presentation") {
    return (
      <Badge tone="info">{i18n.t("admin.templates.badge.presentation")}</Badge>
    );
  }
  if (kind === "diagram") {
    return (
      <Badge tagColorRole="tag.teal">
        {i18n.t("admin.templates.badge.diagram")}
      </Badge>
    );
  }
  return null;
}

type I18nLike = {
  t: (key: string, args?: Record<string, unknown>) => string;
};

type TemplateStatusKind = "active" | "disabled" | "archived" | "unknown";
type TemplateSourceKind = "bundle" | "builtin" | "unknown";
type TemplateRevisionStateKind =
  "draft" | "validated" | "published" | "deprecated" | "archived" | "unknown";
type TemplateSelectionModeKind = "published" | "pinnedRevision" | "unknown";
type TemplateProvisioningModeKind =
  "seedOnce" | "managedUntilLocalEdit" | "manualUpdate" | "unknown";

function normalizedEnumToken(value: string | null | undefined) {
  return String(value ?? "")
    .trim()
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/[\s-]+/g, "_")
    .toLowerCase();
}

export function templateStatusKind(
  status: string | null | undefined,
): TemplateStatusKind {
  switch (
    String(status ?? "")
      .trim()
      .toLowerCase()
  ) {
    case "active":
      return "active";
    case "disabled":
      return "disabled";
    case "archived":
      return "archived";
    default:
      return "unknown";
  }
}

export function templateSourceKind(
  source: string | null | undefined,
): TemplateSourceKind {
  switch (
    String(source ?? "")
      .trim()
      .toLowerCase()
  ) {
    case "bundle":
      return "bundle";
    case "builtin":
      return "builtin";
    default:
      return "unknown";
  }
}

export function templateRevisionStateKind(
  state: string | null | undefined,
): TemplateRevisionStateKind {
  switch (normalizedEnumToken(state)) {
    case "draft":
      return "draft";
    case "validated":
      return "validated";
    case "published":
      return "published";
    case "deprecated":
      return "deprecated";
    case "archived":
      return "archived";
    default:
      return "unknown";
  }
}

export function templateSelectionModeKind(
  mode: string | null | undefined,
): TemplateSelectionModeKind {
  switch (normalizedEnumToken(mode)) {
    case "published":
      return "published";
    case "pinned_revision":
      return "pinnedRevision";
    default:
      return "unknown";
  }
}

export function templateProvisioningModeKind(
  mode: string | null | undefined,
): TemplateProvisioningModeKind {
  switch (normalizedEnumToken(mode)) {
    case "seed_once":
      return "seedOnce";
    case "managed_until_local_edit":
      return "managedUntilLocalEdit";
    case "manual_update":
      return "manualUpdate";
    default:
      return "unknown";
  }
}

export function presentationAspectRatioLabel(
  i18n: I18nLike,
  ratio: string | null | undefined,
): string {
  const normalized = String(ratio ?? "").trim();
  if (!normalized) return "\u2014";
  if (normalized.toLowerCase() === "custom") {
    return i18n.t("admin.documents.custom");
  }
  return normalized;
}

export function presentationLayoutRoleLabel(
  i18n: I18nLike,
  role: string | null | undefined,
): string {
  switch (normalizedEnumToken(role)) {
    case "title":
      return i18n.t("admin.templates.presentation.layout-role.title");
    case "section":
      return i18n.t("admin.templates.presentation.layout-role.section");
    case "content":
      return i18n.t("admin.templates.presentation.layout-role.content");
    case "two_column":
      return i18n.t("admin.templates.presentation.layout-role.two-column");
    case "media_text":
      return i18n.t("admin.templates.presentation.layout-role.media-text");
    case "table":
      return i18n.t("admin.templates.presentation.layout-role.table");
    case "blank":
      return i18n.t("admin.templates.presentation.layout-role.blank");
    case "custom":
      return i18n.t("admin.documents.custom");
    default:
      return String(role ?? "\u2014");
  }
}

export function diagramFormatLabel(format: string | null | undefined): string {
  switch (
    String(format ?? "")
      .trim()
      .toLowerCase()
  ) {
    case "mermaid":
      return "Mermaid";
    case "bpmn":
      return "BPMN";
    default:
      return String(format ?? "\u2014");
  }
}

export function diagramComplexityLabel(
  i18n: I18nLike,
  complexity: string | null | undefined,
): string {
  switch (normalizedEnumToken(complexity)) {
    case "starter":
      return i18n.t("admin.templates.diagram.complexity.starter");
    case "advanced":
      return i18n.t("admin.templates.diagram.complexity.advanced");
    default:
      return String(complexity ?? "\u2014");
  }
}

export function DiagramComplexityBadge({
  complexity,
}: {
  complexity: "starter" | "advanced" | string;
}) {
  const i18n = useI18n();
  const normalized = normalizedEnumToken(complexity);
  const label = diagramComplexityLabel(i18n, complexity);
  if (normalized === "advanced") {
    return <Badge tone="info">{label}</Badge>;
  }
  return <Badge tone="neutral">{label}</Badge>;
}

const DIAGRAM_CATEGORY_KEYS = {
  processes: "com.myoxus.diagrams.catalog.category.processes",
  software: "com.myoxus.diagrams.catalog.category.software",
  planning: "com.myoxus.diagrams.catalog.category.planning",
  data: "com.myoxus.diagrams.catalog.category.data",
} as const;

export function diagramCategoryLabel(
  i18n: I18nLike,
  category: string | null | undefined,
): string {
  const normalized = String(category ?? "")
    .trim()
    .toLowerCase();
  if (!normalized) return "\u2014";
  if (!Object.hasOwn(DIAGRAM_CATEGORY_KEYS, normalized)) return normalized;
  const categoryKey = normalized as keyof typeof DIAGRAM_CATEGORY_KEYS;
  const key = DIAGRAM_CATEGORY_KEYS[categoryKey];
  const translated = i18n.t(DIAGRAM_CATEGORY_KEYS[categoryKey]);
  if (!translated || translated === key) return normalized;
  return translated.split(/\r?\n/)[0]?.trim() || normalized;
}

const DIAGRAM_TYPE_KEYS = {
  flowchart: "com.myoxus.editor.mermaid.diagram-type-flowchart",
  sequenceDiagram: "com.myoxus.editor.mermaid.diagram-type-sequence",
  "stateDiagram-v2": "com.myoxus.editor.mermaid.diagram-type-state",
  classDiagram: "com.myoxus.editor.mermaid.diagram-type-class",
  erDiagram: "com.myoxus.editor.mermaid.diagram-type-er",
  architecture: "com.myoxus.editor.mermaid.diagram-type-architecture",
  c4: "com.myoxus.editor.mermaid.diagram-type-c4",
  block: "com.myoxus.editor.mermaid.diagram-type-block",
  requirementDiagram: "com.myoxus.editor.mermaid.diagram-type-requirement",
  mindmap: "com.myoxus.editor.mermaid.diagram-type-mindmap",
  gitGraph: "com.myoxus.editor.mermaid.diagram-type-git-graph",
  gantt: "com.myoxus.editor.mermaid.diagram-type-gantt",
  timeline: "com.myoxus.editor.mermaid.diagram-type-timeline",
  kanban: "com.myoxus.editor.mermaid.diagram-type-kanban",
  journey: "com.myoxus.editor.mermaid.diagram-type-journey",
  packet: "com.myoxus.editor.mermaid.diagram-type-packet",
  pie: "com.myoxus.editor.mermaid.diagram-type-pie",
  quadrantChart: "com.myoxus.editor.mermaid.diagram-type-quadrant",
  radar: "com.myoxus.editor.mermaid.diagram-type-radar",
  sankey: "com.myoxus.editor.mermaid.diagram-type-sankey",
  xychart: "com.myoxus.editor.mermaid.diagram-type-xychart",
  treemap: "com.myoxus.editor.mermaid.diagram-type-treemap",
} as const;

const DIAGRAM_TYPE_LABELS: Record<string, string> = {
  flowchart: "Flowchart",
  sequenceDiagram: "Sequence Diagram",
  "stateDiagram-v2": "State Diagram",
  classDiagram: "Class Diagram",
  erDiagram: "ER Diagram",
  architecture: "Architecture",
  c4: "C4",
  block: "Block Diagram",
  requirementDiagram: "Requirement Diagram",
  mindmap: "Mindmap",
  gitGraph: "Git Graph",
  gantt: "Gantt",
  timeline: "Timeline",
  kanban: "Kanban",
  journey: "User Journey",
  packet: "Packet",
  pie: "Pie Chart",
  quadrantChart: "Quadrant Chart",
  radar: "Radar Chart",
  sankey: "Sankey",
  xychart: "XY Chart",
  treemap: "Treemap",
  bpmn: "BPMN",
};

export function diagramTypeLabel(
  i18n: I18nLike,
  diagramType: string | null | undefined,
): string {
  const normalized = String(diagramType ?? "").trim();
  if (!normalized) return "\u2014";
  if (normalized.toLowerCase() === "bpmn") {
    return "BPMN";
  }
  if (Object.hasOwn(DIAGRAM_TYPE_KEYS, normalized)) {
    const typeKey = normalized as keyof typeof DIAGRAM_TYPE_KEYS;
    const key = DIAGRAM_TYPE_KEYS[typeKey];
    const translated = i18n.t(DIAGRAM_TYPE_KEYS[typeKey]);
    if (translated && translated !== key) {
      return translated;
    }
  }
  return DIAGRAM_TYPE_LABELS[normalized] ?? normalized;
}

export function templateStatusLabel(
  i18n: I18nLike,
  status: string | null | undefined,
) {
  switch (templateStatusKind(status)) {
    case "active":
      return i18n.t("admin.templates.badge.active");
    case "disabled":
      return i18n.t("admin.common.disabled");
    case "archived":
      return i18n.t("admin.templates.badge.archived");
    default:
      return String(status ?? "\u2014");
  }
}

export function templateSourceLabel(
  i18n: I18nLike,
  source: string | null | undefined,
) {
  switch (templateSourceKind(source)) {
    case "builtin":
      return i18n.t("admin.templates.source.builtin");
    case "bundle":
      return i18n.t("admin.templates.source.bundle");
    default:
      return String(source ?? "\u2014");
  }
}

export function templateSelectionModeLabel(
  i18n: I18nLike,
  mode: string | null | undefined,
) {
  switch (templateSelectionModeKind(mode)) {
    case "published":
      return i18n.t("admin.templates.badge.published");
    case "pinnedRevision":
      return i18n.t("admin.templates.badge.pinned");
    default:
      return String(mode ?? "\u2014");
  }
}

export function templateProvisioningModeLabel(
  i18n: I18nLike,
  mode: string | null | undefined,
) {
  switch (templateProvisioningModeKind(mode)) {
    case "seedOnce":
      return i18n.t("admin.templates.badge.seed-once");
    case "managedUntilLocalEdit":
      return i18n.t("admin.templates.badge.managed");
    case "manualUpdate":
      return i18n.t("admin.templates.badge.manual");
    default:
      return String(mode ?? "\u2014");
  }
}

export function TemplateStatusBadge({
  status,
}: {
  status: TemplateStatus | string;
}) {
  const i18n = useI18n();
  switch (templateStatusKind(status)) {
    case "active":
      return <Badge tone="success">{templateStatusLabel(i18n, status)}</Badge>;
    case "disabled":
      return <Badge tone="error">{templateStatusLabel(i18n, status)}</Badge>;
    case "archived":
      return <Badge tone="neutral">{templateStatusLabel(i18n, status)}</Badge>;
    default:
      return <Badge tone="neutral">{status}</Badge>;
  }
}

export function templateRevisionStateLabel(
  i18n: I18nLike,
  state: string | null | undefined,
) {
  switch (templateRevisionStateKind(state)) {
    case "published":
      return i18n.t("admin.templates.badge.published");
    case "validated":
      return i18n.t("admin.templates.badge.validated");
    case "draft":
      return i18n.t("admin.templates.badge.draft");
    case "deprecated":
      return i18n.t("admin.templates.badge.deprecated");
    case "archived":
      return i18n.t("admin.templates.badge.archived");
    default:
      return String(state ?? "\u2014");
  }
}

export function TemplateRevisionStateBadge({
  state,
}: {
  state: TemplateRevisionState | string;
}) {
  const i18n = useI18n();
  switch (templateRevisionStateKind(state)) {
    case "published":
      return (
        <Badge tone="success">{templateRevisionStateLabel(i18n, state)}</Badge>
      );
    case "validated":
      return (
        <Badge tone="info">{templateRevisionStateLabel(i18n, state)}</Badge>
      );
    case "draft":
      return (
        <Badge tone="warning">{templateRevisionStateLabel(i18n, state)}</Badge>
      );
    case "deprecated":
      return (
        <Badge tone="error">{templateRevisionStateLabel(i18n, state)}</Badge>
      );
    case "archived":
      return (
        <Badge tone="neutral">{templateRevisionStateLabel(i18n, state)}</Badge>
      );
    default:
      return <Badge tone="neutral">{state}</Badge>;
  }
}

export function TemplateSelectionModeBadge({
  mode,
}: {
  mode: TemplateSelectionMode | string;
}) {
  const i18n = useI18n();
  switch (templateSelectionModeKind(mode)) {
    case "published":
      return (
        <Badge tone="success">{templateSelectionModeLabel(i18n, mode)}</Badge>
      );
    case "pinnedRevision":
      return (
        <Badge tone="warning">{templateSelectionModeLabel(i18n, mode)}</Badge>
      );
    default:
      return <Badge tone="neutral">{mode}</Badge>;
  }
}

export function TemplateProvisioningModeBadge({
  mode,
}: {
  mode: TemplateProvisioningMode | string;
}) {
  const i18n = useI18n();
  switch (templateProvisioningModeKind(mode)) {
    case "seedOnce":
      return (
        <Badge tone="info">{templateProvisioningModeLabel(i18n, mode)}</Badge>
      );
    case "managedUntilLocalEdit":
      return (
        <Badge tone="success">
          {templateProvisioningModeLabel(i18n, mode)}
        </Badge>
      );
    case "manualUpdate":
      return (
        <Badge tone="warning">
          {templateProvisioningModeLabel(i18n, mode)}
        </Badge>
      );
    default:
      return <Badge tone="neutral">{mode}</Badge>;
  }
}

export function TemplateEnabledBadge({ enabled }: { enabled: boolean }) {
  const i18n = useI18n();
  return enabled ? (
    <Badge tone="success">{i18n.t("admin.templates.badge.yes")}</Badge>
  ) : (
    <Badge tone="error">{i18n.t("admin.templates.badge.no")}</Badge>
  );
}

export type TemplateJobStateKind =
  "completed" | "running" | "pending" | "failed" | "cancelled" | "unknown";
export type TemplateJobKindNormalized = "import" | "reconcile" | "unknown";
export type TemplateInstanceStateKind =
  "ok" | "updateAvailable" | "detached" | "retired" | "error" | "unknown";

export function templateJobStateKind(
  state: string | null | undefined,
): TemplateJobStateKind {
  switch (normalizedEnumToken(state)) {
    case "completed":
      return "completed";
    case "running":
      return "running";
    case "pending":
      return "pending";
    case "failed":
      return "failed";
    case "cancelled":
      return "cancelled";
    default:
      return "unknown";
  }
}

export function templateJobKind(
  kind: string | null | undefined,
): TemplateJobKindNormalized {
  switch (normalizedEnumToken(kind)) {
    case "import":
      return "import";
    case "reconcile":
      return "reconcile";
    default:
      return "unknown";
  }
}

export function templateInstanceStateKind(
  state: string | null | undefined,
): TemplateInstanceStateKind {
  switch (normalizedEnumToken(state)) {
    case "ok":
      return "ok";
    case "update_available":
      return "updateAvailable";
    case "detached":
      return "detached";
    case "retired":
      return "retired";
    case "error":
      return "error";
    default:
      return "unknown";
  }
}

export function TemplateJobStateBadge({
  state,
}: {
  state: TemplateJobState | string;
}) {
  const i18n = useI18n();
  switch (templateJobStateKind(state)) {
    case "completed":
      return (
        <Badge tone="success">
          {i18n.t("admin.templates.badge.completed")}
        </Badge>
      );
    case "running":
      return (
        <Badge tone="info">{i18n.t("admin.templates.badge.running")}</Badge>
      );
    case "pending":
      return (
        <Badge tone="warning">{i18n.t("admin.templates.badge.pending")}</Badge>
      );
    case "failed":
      return (
        <Badge tone="error">{i18n.t("admin.templates.badge.failed")}</Badge>
      );
    case "cancelled":
      return (
        <Badge tone="neutral">
          {i18n.t("admin.templates.badge.cancelled")}
        </Badge>
      );
    default:
      return <Badge tone="neutral">{state}</Badge>;
  }
}

export function templateJobKindLabel(
  i18n: I18nLike,
  kind: string | null | undefined,
) {
  switch (templateJobKind(kind)) {
    case "import":
      return i18n.t("admin.templates.badge.import");
    case "reconcile":
      return i18n.t("admin.templates.badge.reconcile");
    default:
      return String(kind ?? "");
  }
}

export function TemplateJobKindBadge({
  kind,
}: {
  kind: TemplateJobKind | string;
}) {
  const i18n = useI18n();
  switch (templateJobKind(kind)) {
    case "import":
      return <Badge tone="info">{templateJobKindLabel(i18n, kind)}</Badge>;
    case "reconcile":
      return <Badge tone="warning">{templateJobKindLabel(i18n, kind)}</Badge>;
    default:
      return <Badge tone="neutral">{kind}</Badge>;
  }
}

export function TemplateInstanceStateBadge({
  state,
}: {
  state: TemplateInstanceState | string;
}) {
  const i18n = useI18n();
  switch (templateInstanceStateKind(state)) {
    case "ok":
      return <Badge tone="success">{i18n.t("admin.templates.badge.ok")}</Badge>;
    case "updateAvailable":
      return (
        <Badge tone="info">
          {i18n.t("admin.templates.badge.update-available")}
        </Badge>
      );
    case "detached":
      return (
        <Tooltip
          content={i18n.t("admin.templates.badge.detached.tooltip")}
          events={{ hover: true, focus: true, touch: false }}
          options={{ style: { maxWidth: "20rem", whiteSpace: "normal" } }}
        >
          <Badge tone="neutral" tabIndex={0}>
            {i18n.t("admin.templates.badge.detached")}
          </Badge>
        </Tooltip>
      );
    case "retired":
      return (
        <Badge tone="neutral">{i18n.t("admin.templates.badge.retired")}</Badge>
      );
    case "error":
      return (
        <Badge tone="error">{i18n.t("admin.templates.badge.error")}</Badge>
      );
    default:
      return <Badge tone="neutral">{state}</Badge>;
  }
}
