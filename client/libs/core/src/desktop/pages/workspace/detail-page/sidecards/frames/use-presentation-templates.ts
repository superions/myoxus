// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { DocsService } from "@myoxus/core/modules/doc";
import {
  TemplateDocService,
  type WorkspacePresentationTemplateDescriptor,
} from "@myoxus/core/modules/template-doc";
import { extractPresentationTemplateApplyPayload } from "@myoxus/core/modules/template-doc/services/presentation-template-materializer";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { useServiceOptional } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import type {
  FrameNavigatorController,
  PresentationTemplateApplyPayload,
} from "@virgultum/editor/fragments/frame-panel";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

type CachedTemplatePayload = {
  applyPayload: PresentationTemplateApplyPayload;
  assetsUploaded: boolean;
};

/**
 * Module-scoped cache keyed by `${workspaceId}:${revisionId}` so switching
 * between the top Presentation Authoring Ribbon and the right-hand Slides
 * sidecard reuses decoded layouts and already-uploaded template assets.
 */
const sharedPayloadCache = new Map<string, CachedTemplatePayload>();

export interface UsePresentationTemplatesOptions {
  controller: FrameNavigatorController;
  readonly: boolean;
  deckTemplateId?: string;
  /** Optional override for unit tests rendering outside a full Workspace DI scope. */
  providedTemplates?: readonly WorkspacePresentationTemplateDescriptor[];
  /** Optional decoded payload loader override for unit tests. */
  loadTemplatePayload?: (
    template: WorkspacePresentationTemplateDescriptor,
  ) => Promise<PresentationTemplateApplyPayload>;
  onLayoutAdded?: () => void;
  onDesignApplied?: () => void;
}

export function usePresentationTemplates({
  controller,
  readonly,
  deckTemplateId,
  providedTemplates,
  loadTemplatePayload,
  onLayoutAdded,
  onDesignApplied,
}: UsePresentationTemplatesOptions) {
  const t = useI18n();
  const docsService = useServiceOptional(DocsService);
  const templateDocService = useServiceOptional(TemplateDocService);
  const workspace = useServiceOptional(WorkspaceService)?.workspace;

  const [fetchedTemplates, setFetchedTemplates] = useState<
    WorkspacePresentationTemplateDescriptor[]
  >([]);
  const [failedPreviewUrls, setFailedPreviewUrls] = useState<
    ReadonlySet<string>
  >(() => new Set());
  const [applyingAction, setApplyingAction] = useState(false);

  const applyingRef = useRef(false);
  const mountedRef = useRef(true);
  const localPayloadCacheRef = useRef(new Map<string, CachedTemplatePayload>());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const markPreviewFailed = useCallback((url: string) => {
    setFailedPreviewUrls((prev) => {
      if (prev.has(url)) return prev;
      const next = new Set(prev);
      next.add(url);
      return next;
    });
  }, []);

  useEffect(() => {
    if (providedTemplates !== undefined) return;
    if (!templateDocService || workspace?.flavour === "local") {
      setFetchedTemplates([]);
      return;
    }
    let active = true;
    void templateDocService
      .listPresentationTemplates(t.language)
      .then((list) => {
        if (active) setFetchedTemplates(list);
      })
      .catch(() => {
        if (active) setFetchedTemplates([]);
      });
    return () => {
      active = false;
    };
  }, [
    providedTemplates,
    t.language,
    templateDocService,
    workspace?.flavour,
    workspace?.id,
  ]);

  const templates = providedTemplates ?? fetchedTemplates;
  useEffect(() => {
    setFailedPreviewUrls(new Set());
  }, [templates]);

  const activeTemplate = useMemo(() => {
    if (templates.length === 0) return null;
    if (deckTemplateId) {
      const bound = templates.find(
        (item) =>
          item.slug === deckTemplateId || item.templateId === deckTemplateId,
      );
      if (bound) return bound;
    }
    return templates[0];
  }, [deckTemplateId, templates]);

  const resolveTemplatePayload = useCallback(
    async (
      template: WorkspacePresentationTemplateDescriptor,
    ): Promise<PresentationTemplateApplyPayload> => {
      const cacheKey = `${workspace?.id ?? "local"}:${template.revisionId}`;
      const cache = loadTemplatePayload
        ? localPayloadCacheRef.current
        : sharedPayloadCache;
      const cached = cache.get(cacheKey);
      if (cached) {
        return cached.applyPayload;
      }
      if (loadTemplatePayload) {
        const applyPayload = await loadTemplatePayload(template);
        cache.set(cacheKey, {
          applyPayload,
          assetsUploaded: true,
        });
        return applyPayload;
      }
      if (!templateDocService) {
        throw new Error("TemplateDocService unavailable");
      }
      const rawPayload =
        await templateDocService.fetchPresentationLayoutsPayload(
          template.layoutsUrl,
        );
      const extracted = extractPresentationTemplateApplyPayload(
        rawPayload,
        template,
      );
      if (extracted.assets.length > 0 && workspace) {
        const blobSync = workspace.docCollection.blobSync;
        for (const asset of extracted.assets) {
          await blobSync.set(asset.key, asset.blob);
          if (workspace.flavour !== "local") {
            const uploaded = await Promise.resolve(blobSync.upload(asset.key));
            if (uploaded !== true) {
              throw new Error(`Template asset upload failed: ${asset.key}`);
            }
          }
        }
      }
      cache.set(cacheKey, {
        applyPayload: extracted.applyPayload,
        assetsUploaded: true,
      });
      return extracted.applyPayload;
    },
    [loadTemplatePayload, templateDocService, workspace],
  );

  const handleAddSlideFromLayout = useCallback(
    async (
      template: WorkspacePresentationTemplateDescriptor,
      layoutId: string,
    ) => {
      if (applyingRef.current || readonly) return;
      const targetDocId = controller.host?.store.id;
      if (!targetDocId) return;
      applyingRef.current = true;
      setApplyingAction(true);
      try {
        const payload = await resolveTemplatePayload(template);
        if (
          !mountedRef.current ||
          controller.host?.store.id !== targetDocId ||
          controller.host?.store.readonly
        ) {
          return;
        }
        const snapshot =
          payload.layouts.find(
            (item) => item.id.toLowerCase() === layoutId.toLowerCase(),
          ) ?? payload.layouts[0];
        if (!snapshot) {
          controller.createSlideFrame();
        } else {
          controller.createSlideFromLayout(snapshot, snapshot.id);
        }
        onLayoutAdded?.();
      } catch {
        if (mountedRef.current && controller.host?.store.id === targetDocId) {
          notify.error({
            title: t["com.myoxus.sidebar.frame.deck-design.failed"](),
          });
        }
      } finally {
        applyingRef.current = false;
        if (mountedRef.current) {
          setApplyingAction(false);
        }
      }
    },
    [controller, onLayoutAdded, readonly, resolveTemplatePayload, t],
  );

  const handleApplyDesign = useCallback(
    async (template: WorkspacePresentationTemplateDescriptor) => {
      if (applyingRef.current || readonly) return;
      const targetDocId = controller.host?.store.id;
      if (!targetDocId) return;
      applyingRef.current = true;
      setApplyingAction(true);
      try {
        const payload = await resolveTemplatePayload(template);
        if (
          !mountedRef.current ||
          controller.host?.store.id !== targetDocId ||
          controller.host?.store.readonly
        ) {
          return;
        }
        if (controller.applyPresentationTemplate(payload)) {
          const docRecord = docsService?.list.doc$(targetDocId).value;
          if (docRecord && docRecord.primaryMode$.value !== "presentation") {
            void docRecord.setPrimaryMode("presentation");
          }
          notify.success({
            title: t["com.myoxus.sidebar.frame.deck-design.applied"](),
          });
        }
        onDesignApplied?.();
      } catch {
        if (mountedRef.current && controller.host?.store.id === targetDocId) {
          notify.error({
            title: t["com.myoxus.sidebar.frame.deck-design.failed"](),
          });
        }
      } finally {
        applyingRef.current = false;
        if (mountedRef.current) {
          setApplyingAction(false);
        }
      }
    },
    [
      controller,
      docsService,
      onDesignApplied,
      readonly,
      resolveTemplatePayload,
      t,
    ],
  );

  return {
    templates,
    activeTemplate,
    applyingAction,
    failedPreviewUrls,
    markPreviewFailed,
    handleAddSlideFromLayout,
    handleApplyDesign,
  };
}
