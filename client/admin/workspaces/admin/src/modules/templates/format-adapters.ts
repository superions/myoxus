/**
 * Format Adapters — Template Registry
 *
 * Translates raw GraphQL response shapes into domain view-models consumed by
 * tab components.  Components must NOT import raw GraphQL response types
 * directly — use these adapters so that upstream schema changes are absorbed
 * in a single place.
 *
 * All functions are pure (no side-effects, no React dependencies) so they can
 * be tested without rendering anything.
 */

import {
  RevisionStateType,
  type TemplateAssignmentsQuery,
  type TemplateCatalogQuery,
  type TemplateDefaultPoliciesQuery,
  type TemplateJobsQuery,
  type TemplateRevisionsQuery,
  TemplateSourceType,
  TemplateStatusType,
} from "@myoxus/graphql";

// ---------------------------------------------------------------------------
// Raw element aliases (derived from generated query types)
// ---------------------------------------------------------------------------

type RawCatalogEntry = TemplateCatalogQuery["admin"]["templateCatalog"][number];

type RawAssignment =
  TemplateAssignmentsQuery["admin"]["templateAssignments"][number];

type RawRevision = TemplateRevisionsQuery["admin"]["templateRevisions"][number];

type RawJob = TemplateJobsQuery["admin"]["templateJobs"][number];

type RawDefaultPolicy =
  TemplateDefaultPoliciesQuery["admin"]["templateDefaultPolicies"][number];

// ---------------------------------------------------------------------------
// Domain view-models
// ---------------------------------------------------------------------------

/** Catalog entry as consumed by CatalogTab and ArchiveTab. */
export interface CatalogEntryViewModel {
  id: string;
  slug: string;
  title: string;
  description: string | null;
  category: string | null;
  tags: string[];
  /** Authoritative template kind resolved from the active/latest revision manifest (`"page"`, `"edgeless"`, `"presentation"`, `"diagram"`). */
  kind?: string | null;
  /** Normalised to PascalCase TemplateStatusType so badge components work without casts. */
  status: TemplateStatusType;
  /** Whether this template was uploaded via bundle or registered as a code-built builtin. */
  source: TemplateSourceType;
  /** Minimum client version required to apply this template. */
  minClientVersion: number;
  createdAt: string;
  updatedAt: string;
  archivedAt: string | null;
}

/** Assignment (workspace template policy) as consumed by AssignmentsTab. */
export interface AssignmentViewModel {
  id: string;
  workspaceId: string;
  templateId: string;
  selectionMode: string;
  selectedRevisionId: string | null;
  provisioningMode: string;
  isEnabled: boolean;
  createdAt: string;
  updatedAt: string;
}

/** Revision as consumed by VersionsTab and TemplateDetailDrawer. */
export interface RevisionViewModel {
  id: string;
  templateId: string;
  version: string;
  /** Preserve the generated GraphQL enum for lifecycle actions and badges. */
  state: RevisionStateType;
  checksum: string | null;
  kind: string | null;
  coverUrl: string | null;
  presentation: PresentationRevisionInfo | null;
  diagram: DiagramRevisionInfo | null;
  releaseNotes: string | null;
  createdAt: string;
  publishedAt: string | null;
  createdBy: string | null;
}

export interface PresentationLayoutPreviewViewModel {
  id: string;
  role: string;
  title: string;
  previewUrl: string;
}

export interface PresentationRevisionInfo {
  aspectRatio: string | null;
  slideSize: { width: number; height: number } | null;
  coverUrl: string;
  layouts: PresentationLayoutPreviewViewModel[];
}

export type DiagramBundleFormat = "mermaid" | "bpmn";
export type DiagramTemplateComplexity = "starter" | "advanced";

export interface DiagramTemplateLocaleOverrideViewModel {
  title: string;
  description: string | null;
}

export interface DiagramTemplateEntryViewModel {
  id: string;
  diagramType: string;
  category: string;
  complexity: DiagramTemplateComplexity;
  title: string;
  description: string;
  locales: Record<string, DiagramTemplateLocaleOverrideViewModel>;
  tags: string[];
  sourcePath: string;
  previewPath: string | null;
  previewUrl: string | null;
}

export interface DiagramRevisionInfo {
  format: DiagramBundleFormat;
  coverUrl: string | null;
  templates: DiagramTemplateEntryViewModel[];
}

export type AdaptedDiagramInfo = DiagramRevisionInfo;

export function isSupportedTemplateUploadFilename(filename: string): boolean {
  const lower = filename.trim().toLowerCase();
  return (
    lower.endsWith(".zip") || lower.endsWith(".potx") || lower.endsWith(".pptx")
  );
}

export function isPresentationCatalogEntry(entry: {
  kind?: string | null;
}): boolean {
  const normalized = entry.kind?.trim().toLowerCase();
  return (
    normalized === "presentation" ||
    normalized === "presentation_template_bundle"
  );
}

export function isDiagramCatalogEntry(entry: {
  kind?: string | null;
}): boolean {
  const normalized = entry.kind?.trim().toLowerCase();
  return normalized === "diagram" || normalized === "diagram_template_bundle";
}

export const isDiagramTemplateEntry = isDiagramCatalogEntry;

export function cssAspectRatioForPresentation(
  aspectRatio: string | null | undefined,
  slideSize?: { width: number; height: number } | null,
): string {
  const match = aspectRatio
    ?.trim()
    .match(/^(\d+(?:\.\d+)?)\s*[:/]\s*(\d+(?:\.\d+)?)$/);
  if (match) {
    const w = Number(match[1]);
    const h = Number(match[2]);
    if (Number.isFinite(w) && Number.isFinite(h) && w > 0 && h > 0) {
      return `${w} / ${h}`;
    }
  }
  if (
    slideSize &&
    Number.isFinite(slideSize.width) &&
    Number.isFinite(slideSize.height) &&
    slideSize.width > 0 &&
    slideSize.height > 0
  ) {
    return `${slideSize.width} / ${slideSize.height}`;
  }
  return "16 / 9";
}

/**
 * Extracts authenticated WebP preview metadata from a template revision when
 * its manifest describes a `kind: "presentation"` bundle.
 */
export function extractPresentationRevisionInfo(
  revision:
    | {
        id: string;
        kind?: string | null;
        coverUrl?: string | null;
        manifest?: unknown;
      }
    | null
    | undefined,
): PresentationRevisionInfo | null {
  if (!revision) {
    return null;
  }
  const manifest =
    revision.manifest && typeof revision.manifest === "object"
      ? (revision.manifest as Record<string, unknown>)
      : null;
  const manifestKind =
    typeof revision.kind === "string"
      ? revision.kind
      : typeof manifest?.kind === "string"
        ? manifest.kind
        : null;
  if (manifestKind?.toLowerCase() !== "presentation") {
    return null;
  }
  const presentation =
    manifest?.presentation && typeof manifest.presentation === "object"
      ? (manifest.presentation as Record<string, unknown>)
      : null;
  const aspectRatio =
    typeof presentation?.aspect_ratio === "string"
      ? presentation.aspect_ratio
      : typeof presentation?.aspectRatio === "string"
        ? presentation.aspectRatio
        : null;
  const rawSlideSize =
    (presentation?.slide_size && typeof presentation.slide_size === "object"
      ? (presentation.slide_size as Record<string, unknown>)
      : null) ??
    (presentation?.slideSize && typeof presentation.slideSize === "object"
      ? (presentation.slideSize as Record<string, unknown>)
      : null);
  const slideSize =
    rawSlideSize &&
    typeof rawSlideSize.width === "number" &&
    typeof rawSlideSize.height === "number" &&
    Number.isFinite(rawSlideSize.width) &&
    Number.isFinite(rawSlideSize.height) &&
    rawSlideSize.width > 0 &&
    rawSlideSize.height > 0
      ? { width: rawSlideSize.width, height: rawSlideSize.height }
      : null;
  const rawLayouts = Array.isArray(presentation?.layouts)
    ? presentation.layouts
    : [];
  const layouts: PresentationLayoutPreviewViewModel[] = [];
  for (const raw of rawLayouts) {
    if (!raw || typeof raw !== "object") continue;
    const item = raw as Record<string, unknown>;
    const id = typeof item.id === "string" ? item.id.trim() : "";
    if (!id) continue;
    const role = typeof item.role === "string" ? item.role : "custom";
    const title = typeof item.title === "string" ? item.title : id;
    layouts.push({
      id,
      role,
      title,
      previewUrl: `/api/templates/revisions/${encodeURIComponent(revision.id)}/layouts/${encodeURIComponent(id)}/preview`,
    });
  }
  const coverUrl =
    typeof revision.coverUrl === "string" && revision.coverUrl.trim().length > 0
      ? revision.coverUrl
      : `/api/templates/revisions/${encodeURIComponent(revision.id)}/preview`;
  return {
    aspectRatio,
    slideSize,
    coverUrl,
    layouts,
  };
}

function readTrimmedString(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function parseDiagramLocaleOverrides(
  raw: unknown,
): Record<string, DiagramTemplateLocaleOverrideViewModel> {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return {};
  }
  const result: Record<string, DiagramTemplateLocaleOverrideViewModel> = {};
  for (const [localeKey, value] of Object.entries(
    raw as Record<string, unknown>,
  )) {
    const normalizedKey = localeKey.trim();
    if (!normalizedKey || !value || typeof value !== "object") continue;
    const item = value as Record<string, unknown>;
    const title = readTrimmedString(item.title);
    if (!title) continue;
    result[normalizedKey] = {
      title,
      description: readTrimmedString(item.description),
    };
  }
  return result;
}

/**
 * Resolves the localized title and description for a diagram template entry,
 * matching the active UI locale (exact tag then base language) with fallback
 * to the entry's default copy.
 */
export function resolveDiagramTemplateEntryCopy(
  entry: Pick<
    DiagramTemplateEntryViewModel,
    "title" | "description" | "locales"
  >,
  language?: string | null,
): { title: string; description: string } {
  const normalizedLang = language?.trim().replace(/_/g, "-").toLowerCase();
  if (!normalizedLang) {
    return { title: entry.title, description: entry.description };
  }
  const baseLang = normalizedLang.split("-")[0] ?? normalizedLang;
  const candidates =
    baseLang === normalizedLang ? [normalizedLang] : [normalizedLang, baseLang];
  const localeEntries = Object.entries(entry.locales);
  for (const candidate of candidates) {
    const match = localeEntries.find(
      ([key]) => key.replace(/_/g, "-").toLowerCase() === candidate,
    );
    if (match) {
      const override = match[1];
      return {
        title: override.title || entry.title,
        description: override.description ?? entry.description,
      };
    }
  }
  return { title: entry.title, description: entry.description };
}

/**
 * Extracts managed diagram bundle metadata from a template revision when its
 * manifest describes a `kind: "diagram"` (`diagram_template_bundle`) bundle.
 *
 * Cover preview URLs are only populated when the revision or manifest actually
 * declares a cover preview so cover-less bundles trigger zero 404 image fetches.
 */
export function extractDiagramRevisionInfo(
  revision:
    | {
        id: string;
        kind?: string | null;
        coverUrl?: string | null;
        manifest?: unknown;
      }
    | null
    | undefined,
): DiagramRevisionInfo | null {
  if (!revision) {
    return null;
  }
  const manifest =
    revision.manifest && typeof revision.manifest === "object"
      ? (revision.manifest as Record<string, unknown>)
      : null;
  const manifestKind =
    typeof revision.kind === "string"
      ? revision.kind
      : typeof manifest?.kind === "string"
        ? manifest.kind
        : null;
  const normalizedKind = manifestKind?.trim().toLowerCase();
  if (
    normalizedKind !== "diagram" &&
    normalizedKind !== "diagram_template_bundle"
  ) {
    return null;
  }
  const diagram =
    manifest?.diagram && typeof manifest.diagram === "object"
      ? (manifest.diagram as Record<string, unknown>)
      : null;
  const rawFormat = readTrimmedString(diagram?.format)?.toLowerCase();
  if (rawFormat !== "mermaid" && rawFormat !== "bpmn") {
    return null;
  }
  const format: DiagramBundleFormat = rawFormat;
  const rawTemplates = Array.isArray(diagram?.templates)
    ? diagram.templates
    : [];
  const templates: DiagramTemplateEntryViewModel[] = [];
  for (const raw of rawTemplates) {
    if (!raw || typeof raw !== "object") continue;
    const item = raw as Record<string, unknown>;
    const id = readTrimmedString(item.id);
    if (!id) continue;
    const diagramType =
      readTrimmedString(item.diagramType) ??
      readTrimmedString(item.diagram_type) ??
      (format === "bpmn" ? "bpmn" : "flowchart");
    const category =
      readTrimmedString(item.category)?.toLowerCase() ?? "processes";
    const rawComplexity = readTrimmedString(item.complexity)?.toLowerCase();
    const complexity: DiagramTemplateComplexity =
      rawComplexity === "advanced" ? "advanced" : "starter";
    const title = readTrimmedString(item.title) ?? id;
    const description = readTrimmedString(item.description) ?? "";
    const locales = parseDiagramLocaleOverrides(item.locales);
    const tags = Array.isArray(item.tags)
      ? item.tags
          .map((tag) => readTrimmedString(tag))
          .filter((tag): tag is string => tag !== null)
      : [];
    const sourcePath =
      readTrimmedString(item.sourcePath) ??
      readTrimmedString(item.source_path) ??
      "";
    const previewPath =
      readTrimmedString(item.previewPath) ??
      readTrimmedString(item.preview_path) ??
      null;
    templates.push({
      id,
      diagramType,
      category,
      complexity,
      title,
      description,
      locales,
      tags,
      sourcePath,
      previewPath,
      previewUrl: previewPath
        ? `/api/templates/revisions/${encodeURIComponent(revision.id)}/diagrams/${encodeURIComponent(id)}/preview`
        : null,
    });
  }
  const explicitCoverUrl = readTrimmedString(revision.coverUrl);
  const manifestPreviewPath =
    readTrimmedString(manifest?.preview_path) ??
    readTrimmedString(manifest?.previewPath);
  const coverUrl =
    explicitCoverUrl ??
    (manifestPreviewPath
      ? `/api/templates/revisions/${encodeURIComponent(revision.id)}/preview`
      : null);
  return {
    format,
    coverUrl,
    templates,
  };
}

/** Default policy as consumed by DefaultPoliciesTab. */
export interface DefaultPolicyViewModel {
  templateId: string;
  applyToNewWorkspaces: boolean;
  selectionMode: string;
  provisioningMode: string;
  createdAt: string;
  updatedAt: string;
}

/** Job record as consumed by JobsTab. */
export interface JobViewModel {
  id: string;
  /** Normalised to uppercase string (IMPORT | RECONCILE). */
  jobType: string;
  /** Normalised to uppercase string. */
  state: string;
  templateId: string | null;
  workspaceId: string | null;
  startedAt: string | null;
  finishedAt: string | null;
  summaryJson: string | null;
}

// ---------------------------------------------------------------------------
// Adapters
// ---------------------------------------------------------------------------

/**
 * Adapts a single raw catalog entry from the GraphQL response into the
 * CatalogEntryViewModel used by CatalogTab and ArchiveTab.
 */
export function adaptCatalogEntry(raw: RawCatalogEntry): CatalogEntryViewModel {
  return {
    id: raw.id,
    slug: raw.slug,
    title: raw.title,
    description: raw.description ?? null,
    category: raw.category ?? null,
    tags: raw.tags ?? [],
    kind: raw.kind ?? null,
    status: raw.status ?? TemplateStatusType.Active,
    source: raw.source ?? TemplateSourceType.Bundle,
    minClientVersion: raw.minClientVersion ?? 0,
    createdAt: raw.createdAt,
    updatedAt: raw.updatedAt,
    archivedAt: raw.archivedAt ?? null,
  };
}

/**
 * Adapts an array of raw catalog entries from the GraphQL response.
 */
export function adaptCatalogEntries(
  raw: RawCatalogEntry[],
): CatalogEntryViewModel[] {
  return raw.map(adaptCatalogEntry);
}

/**
 * Adapts a single workspace template assignment.
 */
export function adaptAssignment(raw: RawAssignment): AssignmentViewModel {
  return {
    id: raw.id,
    workspaceId: raw.workspaceId,
    templateId: raw.templateId,
    selectionMode: String(raw.selectionMode),
    selectedRevisionId: raw.selectedRevisionId ?? null,
    provisioningMode: String(raw.provisioningMode),
    isEnabled: raw.isEnabled,
    createdAt: raw.createdAt,
    updatedAt: raw.updatedAt,
  };
}

/**
 * Adapts an array of workspace template assignments.
 */
export function adaptAssignments(raw: RawAssignment[]): AssignmentViewModel[] {
  return raw.map(adaptAssignment);
}

/**
 * Adapts a single template revision.
 */
export function adaptRevision(raw: RawRevision): RevisionViewModel {
  return {
    id: raw.id,
    templateId: raw.templateId,
    version: raw.version,
    state: raw.state,
    checksum: raw.checksum ?? null,
    kind: raw.kind ?? null,
    coverUrl: raw.coverUrl ?? null,
    presentation: extractPresentationRevisionInfo({
      id: raw.id,
      kind: raw.kind,
      coverUrl: raw.coverUrl,
      manifest: raw.manifest,
    }),
    diagram: extractDiagramRevisionInfo({
      id: raw.id,
      kind: raw.kind,
      coverUrl: raw.coverUrl,
      manifest: raw.manifest,
    }),
    releaseNotes: raw.releaseNotes ?? null,
    createdAt: raw.createdAt,
    publishedAt: raw.publishedAt ?? null,
    createdBy: raw.createdBy ?? null,
  };
}

/**
 * Adapts an array of template revisions.
 */
export function adaptRevisions(raw: RawRevision[]): RevisionViewModel[] {
  return raw.map(adaptRevision);
}

/**
 * Adapts a single template job.
 */
export function adaptJob(raw: RawJob): JobViewModel {
  return {
    id: raw.id,
    jobType: String(raw.jobType),
    state: String(raw.state),
    templateId: raw.templateId ?? null,
    workspaceId: raw.workspaceId ?? null,
    startedAt: raw.startedAt ?? null,
    finishedAt: raw.finishedAt ?? null,
    summaryJson: raw.summaryJson ?? null,
  };
}

/**
 * Adapts an array of template jobs.
 */
export function adaptJobs(raw: RawJob[]): JobViewModel[] {
  return raw.map(adaptJob);
}

/**
 * Adapts a single template default policy.
 */
export function adaptDefaultPolicy(
  raw: RawDefaultPolicy,
): DefaultPolicyViewModel {
  return {
    templateId: raw.templateId,
    applyToNewWorkspaces: raw.applyToNewWorkspaces,
    selectionMode: String(raw.selectionMode),
    provisioningMode: String(raw.provisioningMode),
    createdAt: raw.createdAt,
    updatedAt: raw.updatedAt,
  };
}

/**
 * Adapts an array of template default policies.
 */
export function adaptDefaultPolicies(
  raw: RawDefaultPolicy[],
): DefaultPolicyViewModel[] {
  return raw.map(adaptDefaultPolicy);
}
