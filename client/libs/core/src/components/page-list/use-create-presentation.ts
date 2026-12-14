// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { DocsService } from "@myoxus/core/modules/doc";
import type { FolderNode } from "@myoxus/core/modules/organize";
import {
  TemplateDocService,
  TemplateInstantiationService,
} from "@myoxus/core/modules/template-doc";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import { useServiceOptional } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import { Text } from "@virgultum/editor/store";
import { type MouseEvent, useCallback, useRef, useState } from "react";

const PREFERRED_DEFAULT_PRESENTATION_SLUG = "myoxus-clean-16x9";
const FALLBACK_SLIDE_WIDTH = 1600;
const FALLBACK_SLIDE_HEIGHT = 900;
const FALLBACK_SLIDE_BG_HEX = "#ffffff";

const pendingAutoOpenFrames = new Set<string>();

/** Marks a freshly created presentation so its detail view transiently opens the Slides panel once. */
export function markPresentationAutoOpenFrames(docId: string) {
  if (!docId) return;
  pendingAutoOpenFrames.add(docId);
}

/** Consumes the one-shot auto-open Slides handoff for `docId`, if pending. */
export function consumePresentationAutoOpenFrames(docId: string): boolean {
  if (!docId || !pendingAutoOpenFrames.has(docId)) return false;
  pendingAutoOpenFrames.delete(docId);
  return true;
}

export interface UseCreatePresentationOptions {
  folder?: FolderNode;
  onCreated?: (id: string) => void;
}

/**
 * 1-click presentation creation hook.
 *
 * In server-backed workspaces, instantiates the workspace's active starter presentation
 * template from the Template Registry (dynamically themed to the workspace/server branding).
 * Falls back cleanly to a single 16:9 presentation slide in offline/local workspaces or when
 * an administrator has disabled all workspace presentation templates.
 */
export function useCreatePresentation(options?: UseCreatePresentationOptions) {
  const folder = options?.folder;
  const onCreated = options?.onCreated;
  const docs = useServiceOptional(DocsService);
  const templateDocService = useServiceOptional(TemplateDocService);
  const templateInstantiation = useServiceOptional(
    TemplateInstantiationService,
  );
  const wb = useServiceOptional(WorkbenchService)?.workbench;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const allowed =
    useGuard("Workspace_CreateDoc") && !!docs && !!wb && !!workspace;
  const t = useI18n();
  const busyRef = useRef(false);
  const [pending, setPending] = useState(false);

  const create = useCallback(
    async (ev?: MouseEvent) => {
      if (!allowed || busyRef.current || !docs || !wb || !workspace) {
        return false;
      }
      busyRef.current = true;
      setPending(true);
      const at = inferOpenMode(ev);
      const origin = wb.activeView$.value;
      const location = origin.location$.value;
      const title = t["com.myoxus.presentation.untitled"]();
      try {
        let docId: string | null = null;
        if (
          workspace.flavour !== "local" &&
          templateDocService &&
          templateInstantiation
        ) {
          try {
            const templates =
              await templateDocService.listPresentationTemplates(t.language);
            const chosen =
              templates.find(
                (item) => item.slug === PREFERRED_DEFAULT_PRESENTATION_SLUG,
              ) ?? templates[0];
            if (chosen) {
              docId =
                await templateInstantiation.instantiatePresentationTemplate(
                  chosen,
                  { title },
                );
            }
          } catch {
            // Fall back to a minimal 16:9 presentation deck below if the
            // workspace has no reachable template revision.
            docId = null;
          }
        }

        if (!docId) {
          const record = docs.createDoc({
            title,
            primaryMode: "presentation",
            skipInit: true,
          });
          const docStore = workspace.docCollection
            .getDoc(record.id)
            ?.getStore();
          if (docStore) {
            docStore.load(() => {
              docStore.spaceDoc.transact(() => {
                const pageBlockId = docStore.addBlock("myoxus:page", {
                  title: new Text(title),
                });
                const surfaceId = docStore.addBlock(
                  "myoxus:surface" as never,
                  {
                    presentationDeckMeta: {
                      aspectRatio: "16:9",
                      slideSize: {
                        width: FALLBACK_SLIDE_WIDTH,
                        height: FALLBACK_SLIDE_HEIGHT,
                      },
                      defaultTransition: { type: "fade", durationMs: 350 },
                    },
                  } as never,
                  pageBlockId,
                );
                docStore.addBlock(
                  "myoxus:frame" as never,
                  {
                    title: new Text("Slide 1"),
                    xywh: JSON.stringify([
                      0,
                      0,
                      FALLBACK_SLIDE_WIDTH,
                      FALLBACK_SLIDE_HEIGHT,
                    ]),
                    presentationIndex: "a0",
                    slideLayout: "title",
                    background: FALLBACK_SLIDE_BG_HEX,
                  } as never,
                  surfaceId,
                );
              }, docStore.spaceDoc.clientID);
              docStore.history.undoManager.clear();
            });
          }
          docId = record.id;
        }

        if (folder) {
          folder.createLink("doc", docId, folder.indexAt("before"));
        }
        onCreated?.(docId);
        markPresentationAutoOpenFrames(docId);
        if (
          wb.activeView$.value === origin &&
          location === origin.location$.value
        ) {
          wb.openDoc(docId, { at });
        }
        return true;
      } catch {
        notify.error({
          title: t["com.myoxus.sidebar.frame.deck-design.failed"](),
        });
        return false;
      } finally {
        busyRef.current = false;
        setPending(false);
      }
    },
    [
      allowed,
      docs,
      folder,
      onCreated,
      t,
      templateDocService,
      templateInstantiation,
      wb,
      workspace,
    ],
  );

  return { create: allowed ? create : undefined, pending };
}
