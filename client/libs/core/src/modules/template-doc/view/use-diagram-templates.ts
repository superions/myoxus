// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { useServiceOptional } from "@myoxus/infra";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { WorkspaceService } from "../../workspace";
import {
  type DiagramTemplateFormat,
  normalizeDiagramTemplateType,
  TemplateDocService,
  type WorkspaceDiagramTemplateBundleDescriptor,
  type WorkspaceDiagramTemplateEntryDescriptor,
} from "../services/template-doc";

export type DiagramTemplatesStatus = "idle" | "loading" | "ready" | "error";

export interface UseDiagramTemplatesOptions {
  format?: DiagramTemplateFormat;
  diagramType?: string;
  /** Optional pre-loaded bundle list for tests, stories, or parent-owned queries. */
  providedTemplates?: readonly WorkspaceDiagramTemplateBundleDescriptor[];
  /** Optional source loader override paired with `providedTemplates` or tests. */
  loadSource?: (
    entry: WorkspaceDiagramTemplateEntryDescriptor,
    signal?: AbortSignal,
  ) => Promise<string>;
  /** Controls whether fetching is active. Defaults to `true`. */
  enabled?: boolean;
}

export interface UseDiagramTemplatesResult {
  status: DiagramTemplatesStatus;
  bundles: readonly WorkspaceDiagramTemplateBundleDescriptor[];
  entries: readonly WorkspaceDiagramTemplateEntryDescriptor[];
  error: Error | null;
  refresh: () => void;
  refreshSilent: () => void;
  failedPreviewUrls: ReadonlySet<string>;
  markPreviewFailed: (url: string) => void;
  loadSource: (
    entry: WorkspaceDiagramTemplateEntryDescriptor,
    signal?: AbortSignal,
  ) => Promise<string>;
}

const EMPTY_BUNDLES: readonly WorkspaceDiagramTemplateBundleDescriptor[] = [];

function filterProvidedBundles(
  bundles: readonly WorkspaceDiagramTemplateBundleDescriptor[],
  format?: DiagramTemplateFormat,
  normalizedDiagramType?: string,
): readonly WorkspaceDiagramTemplateBundleDescriptor[] {
  if (!format && !normalizedDiagramType) {
    return bundles;
  }
  const filtered: WorkspaceDiagramTemplateBundleDescriptor[] = [];
  for (const bundle of bundles) {
    if (format && bundle.format !== format) {
      continue;
    }
    if (!normalizedDiagramType) {
      filtered.push(bundle);
      continue;
    }
    const matchingTemplates = bundle.templates.filter(
      (entry) =>
        normalizeDiagramTemplateType(entry.diagramType) ===
        normalizedDiagramType,
    );
    if (matchingTemplates.length > 0) {
      filtered.push({
        ...bundle,
        templates: matchingTemplates,
      });
    }
  }
  return filtered;
}

interface FetchState {
  key: string | null;
  tick: number;
  status: DiagramTemplatesStatus;
  bundles: readonly WorkspaceDiagramTemplateBundleDescriptor[];
  error: Error | null;
}

/**
 * Shared React hook for loading authorized diagram template bundles and their
 * on-demand source payloads, keyed by workspace, locale, format and normalized
 * diagram family.
 */
export function useDiagramTemplates({
  format,
  diagramType,
  providedTemplates,
  loadSource: loadSourceOverride,
  enabled = true,
}: UseDiagramTemplatesOptions = {}): UseDiagramTemplatesResult {
  const t = useI18n();
  const locale = t.language || "en";
  const templateDocService = useServiceOptional(TemplateDocService);
  const workspaceService = useServiceOptional(WorkspaceService);
  const workspaceId = workspaceService?.workspace.id ?? null;
  const workspaceFlavour = workspaceService?.workspace.flavour ?? null;
  const normalizedDiagramType = useMemo(
    () => (diagramType ? normalizeDiagramTemplateType(diagramType) : ""),
    [diagramType],
  );

  const requestKey = useMemo(
    () =>
      JSON.stringify([
        workspaceId,
        workspaceFlavour,
        locale,
        format ?? null,
        normalizedDiagramType || null,
      ]),
    [format, locale, normalizedDiagramType, workspaceFlavour, workspaceId],
  );

  const [reloadTick, setReloadTick] = useState(0);
  const mountedRef = useRef(true);
  const requestSeqRef = useRef(0);
  const currentKeyRef = useRef(requestKey);
  currentKeyRef.current = requestKey;
  const silentInFlightKeyRef = useRef<string | null>(null);
  const loadedRef = useRef<{
    key: string;
    tick: number;
    status: DiagramTemplatesStatus;
  } | null>(null);
  const [fetchState, setFetchState] = useState<FetchState>({
    key: null,
    tick: -1,
    status: "idle",
    bundles: EMPTY_BUNDLES,
    error: null,
  });
  const [failedPreviewUrls, setFailedPreviewUrls] = useState<
    ReadonlySet<string>
  >(() => new Set());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const markPreviewFailed = useCallback((url: string) => {
    if (!url) return;
    setFailedPreviewUrls((previous) => {
      if (previous.has(url)) return previous;
      const next = new Set(previous);
      next.add(url);
      return next;
    });
  }, []);

  const refresh = useCallback(() => {
    setFailedPreviewUrls(new Set());
    setReloadTick((value) => value + 1);
  }, []);

  const refreshSilent = useCallback(() => {
    if (
      providedTemplates !== undefined ||
      !enabled ||
      workspaceFlavour === "local" ||
      !templateDocService
    ) {
      return;
    }
    if (
      (loadedRef.current?.key === requestKey &&
        loadedRef.current.status === "loading") ||
      silentInFlightKeyRef.current === requestKey
    ) {
      return;
    }
    const targetKey = requestKey;
    const targetTick = reloadTick;
    const seq = ++requestSeqRef.current;
    silentInFlightKeyRef.current = targetKey;

    void templateDocService
      .listDiagramTemplates({
        locale,
        format,
        diagramType: normalizedDiagramType || undefined,
      })
      .then(
        (bundles) => {
          if (silentInFlightKeyRef.current === targetKey) {
            silentInFlightKeyRef.current = null;
          }
          if (
            !mountedRef.current ||
            seq !== requestSeqRef.current ||
            currentKeyRef.current !== targetKey
          ) {
            return;
          }
          loadedRef.current = {
            key: targetKey,
            tick: targetTick,
            status: "ready",
          };
          setFailedPreviewUrls(new Set());
          setFetchState({
            key: targetKey,
            tick: targetTick,
            status: "ready",
            bundles,
            error: null,
          });
        },
        (cause: unknown) => {
          if (silentInFlightKeyRef.current === targetKey) {
            silentInFlightKeyRef.current = null;
          }
          if (
            !mountedRef.current ||
            seq !== requestSeqRef.current ||
            currentKeyRef.current !== targetKey
          ) {
            return;
          }
          setFetchState((previous) => {
            if (previous.key === targetKey && previous.status === "ready") {
              return previous;
            }
            loadedRef.current = {
              key: targetKey,
              tick: targetTick,
              status: "error",
            };
            return {
              key: targetKey,
              tick: targetTick,
              status: "error",
              bundles: EMPTY_BUNDLES,
              error: cause instanceof Error ? cause : new Error(String(cause)),
            };
          });
        },
      );
  }, [
    enabled,
    format,
    locale,
    normalizedDiagramType,
    providedTemplates,
    reloadTick,
    requestKey,
    templateDocService,
    workspaceFlavour,
  ]);

  useEffect(() => {
    if (providedTemplates !== undefined) {
      setFailedPreviewUrls(new Set());
    }
  }, [providedTemplates]);

  useEffect(() => {
    if (providedTemplates !== undefined || !enabled) {
      return;
    }
    if (workspaceFlavour === "local" || !templateDocService) {
      loadedRef.current = {
        key: requestKey,
        tick: reloadTick,
        status: "ready",
      };
      setFetchState({
        key: requestKey,
        tick: reloadTick,
        status: "ready",
        bundles: EMPTY_BUNDLES,
        error: null,
      });
      return;
    }
    if (
      loadedRef.current?.key === requestKey &&
      loadedRef.current.tick === reloadTick &&
      loadedRef.current.status === "ready"
    ) {
      return;
    }

    let cancelled = false;
    const seq = ++requestSeqRef.current;
    silentInFlightKeyRef.current = null;
    loadedRef.current = {
      key: requestKey,
      tick: reloadTick,
      status: "loading",
    };
    setFetchState((previous) => ({
      key: requestKey,
      tick: reloadTick,
      status: "loading",
      bundles: previous.key === requestKey ? previous.bundles : EMPTY_BUNDLES,
      error: null,
    }));

    void templateDocService
      .listDiagramTemplates({
        locale,
        format,
        diagramType: normalizedDiagramType || undefined,
      })
      .then(
        (bundles) => {
          if (cancelled || !mountedRef.current || seq !== requestSeqRef.current)
            return;
          loadedRef.current = {
            key: requestKey,
            tick: reloadTick,
            status: "ready",
          };
          setFailedPreviewUrls(new Set());
          setFetchState({
            key: requestKey,
            tick: reloadTick,
            status: "ready",
            bundles,
            error: null,
          });
        },
        (cause: unknown) => {
          if (cancelled || !mountedRef.current || seq !== requestSeqRef.current)
            return;
          loadedRef.current = {
            key: requestKey,
            tick: reloadTick,
            status: "error",
          };
          setFetchState({
            key: requestKey,
            tick: reloadTick,
            status: "error",
            bundles: EMPTY_BUNDLES,
            error: cause instanceof Error ? cause : new Error(String(cause)),
          });
        },
      );

    return () => {
      cancelled = true;
    };
  }, [
    enabled,
    format,
    locale,
    normalizedDiagramType,
    providedTemplates,
    reloadTick,
    requestKey,
    templateDocService,
    workspaceFlavour,
  ]);

  const filteredProvidedBundles = useMemo(
    () =>
      providedTemplates !== undefined
        ? filterProvidedBundles(
            providedTemplates,
            format,
            normalizedDiagramType || undefined,
          )
        : null,
    [format, normalizedDiagramType, providedTemplates],
  );

  const effectiveStatus: DiagramTemplatesStatus =
    filteredProvidedBundles !== null
      ? "ready"
      : fetchState.key === requestKey
        ? fetchState.status
        : enabled
          ? workspaceFlavour === "local" || !templateDocService
            ? "ready"
            : "loading"
          : "idle";

  const bundles =
    filteredProvidedBundles !== null
      ? filteredProvidedBundles
      : fetchState.key === requestKey
        ? fetchState.bundles
        : EMPTY_BUNDLES;

  const error =
    filteredProvidedBundles !== null
      ? null
      : fetchState.key === requestKey
        ? fetchState.error
        : null;

  const entries = useMemo<readonly WorkspaceDiagramTemplateEntryDescriptor[]>(
    () => bundles.flatMap((bundle) => bundle.templates),
    [bundles],
  );

  const loadSource = useCallback(
    async (
      entry: WorkspaceDiagramTemplateEntryDescriptor,
      signal?: AbortSignal,
    ): Promise<string> => {
      if (loadSourceOverride) {
        return loadSourceOverride(entry, signal);
      }
      if (!templateDocService) {
        throw new Error("Diagram template service is unavailable");
      }
      return templateDocService.loadDiagramTemplateSource(entry, signal);
    },
    [loadSourceOverride, templateDocService],
  );

  return {
    status: effectiveStatus,
    bundles,
    entries,
    error,
    refresh,
    refreshSilent,
    failedPreviewUrls,
    markPreviewFailed,
    loadSource,
  };
}
