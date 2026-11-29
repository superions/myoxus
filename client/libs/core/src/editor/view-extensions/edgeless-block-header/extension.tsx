// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { MountReactPortal } from "@myoxus/core/editor/portal";
import { JournalService } from "@myoxus/core/modules/journal";
import { FrameworkProvider } from "@myoxus/infra";
import type { DocTitle } from "@virgultum/content/title";
import type { BlockStdScope } from "@virgultum/core/runtime";
import { EmbedSyncedDocConfigExtension } from "@virgultum/editor/blocks/embed-doc";
import { NoteConfigExtension } from "@virgultum/editor/blocks/note";
import { EDGELESS_BLOCK_CHILD_PADDING } from "@virgultum/editor/blocks/root";
import {
  type ViewExtensionContext,
  ViewExtensionProvider,
} from "@virgultum/editor/ext-loader";
import { Bound, Vec } from "@virgultum/editor/global/gfx";
import type { NoteBlockModel } from "@virgultum/editor/model";
import { DocModeProvider } from "@virgultum/editor/shared/services";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { z } from "zod";

import { VirgultumEditorJournalDocTitle } from "../../virgultum/doc-editor/journal-doc-title";
import {
  EdgelessEmbedSyncedDocHeader,
  EdgelessNoteHeader,
} from "./canvas-headers";

const INITIAL_PAGE_NOTE_ZOOM = 0.65;
const TITLE_VERTICAL_OFFSET = 12;

const viewOptionsSchema = z.object({
  isInPeekView: z.boolean(),
  framework: z.instanceof(FrameworkProvider),
  mountPortal: z.custom<MountReactPortal>(),
});

export type EdgelessBlockHeaderViewOptions = z.infer<typeof viewOptionsSchema>;

function hasSingleMermaidChild(note: NoteBlockModel): boolean {
  return (
    note.children.length === 1 && note.children[0]?.flavour === "myoxus:mermaid"
  );
}

function resolveEditorLayoutMetrics(hostView: Element): {
  sidePad: number;
  contentWidth: number;
  hostWidth: number;
} | null {
  const computedStyle = window.getComputedStyle(hostView);
  const sidePad = Number.parseFloat(
    computedStyle.getPropertyValue("--myoxus-editor-side-padding").trim(),
  );
  const contentWidth = Number.parseFloat(
    computedStyle.getPropertyValue("--myoxus-editor-width").trim(),
  );
  if (!Number.isFinite(sidePad) || !Number.isFinite(contentWidth)) {
    return null;
  }
  return {
    sidePad,
    contentWidth,
    hostWidth: hostView.getBoundingClientRect().width,
  };
}

function centerCanvasOnPagePrimaryNote(
  std: BlockStdScope,
  note: NoteBlockModel | undefined,
): boolean {
  const rootId = std.store.root?.id;
  if (!rootId || !note || note.props.edgeless.collapse) return false;
  if (std.get(DocModeProvider).getPrimaryMode(std.store.id) !== "page") {
    return false;
  }

  const hostView = std.view.getBlock(rootId);
  const metrics = hostView ? resolveEditorLayoutMetrics(hostView) : null;
  if (!metrics) return false;

  const horizontalMargin = Math.max(
    0,
    (metrics.hostWidth - metrics.contentWidth) / 2,
  );
  const { viewport } = std.get(GfxControllerIdentifier);
  const expectedAnchor = viewport.toModelCoord(
    metrics.sidePad + horizontalMargin,
    0,
  );
  const noteBounds = Bound.deserialize(note.xywh);
  const actualAnchor = Vec.add(noteBounds.tl, [
    EDGELESS_BLOCK_CHILD_PADDING,
    TITLE_VERTICAL_OFFSET,
  ]);
  const [centerX, centerY] = Vec.sub(actualAnchor, expectedAnchor);

  viewport.setCenter(centerX, centerY);
  viewport.smoothZoom(INITIAL_PAGE_NOTE_ZOOM, undefined, 15);
  return true;
}

function attachNoteTitleElement(
  opts: EdgelessBlockHeaderViewOptions,
  anchor: HTMLElement,
  note: NoteBlockModel,
): () => void {
  if (opts.framework.get(JournalService).getJournalDate(note.store.id)) {
    return opts.mountPortal(
      anchor,
      <VirgultumEditorJournalDocTitle page={note.store} />,
    );
  }
  const el = anchor.ownerDocument.createElement("doc-title") as DocTitle;
  el.doc = note.store;
  anchor.append(el);
  return () => el.remove();
}

function buildHeaderConfigExtensions(opts: EdgelessBlockHeaderViewOptions) {
  const noteExtension = NoteConfigExtension({
    edgelessNoteHeaderVisible: ({ note }) =>
      note.isPageBlock() || hasSingleMermaidChild(note),
    mountEdgelessNoteHeader: (anchor, { note, std }) =>
      opts.mountPortal(anchor, <EdgelessNoteHeader note={note} std={std} />),
    pageBlockTitleVisible: ({ note }) => !hasSingleMermaidChild(note),
    mountPageBlockTitle: (anchor, { note }) =>
      attachNoteTitleElement(opts, anchor, note),
    pageBlockViewportFitAnimation: opts.isInPeekView
      ? undefined
      : ({ std, note }) => centerCanvasOnPagePrimaryNote(std, note),
  });

  const syncedDocExtension = EmbedSyncedDocConfigExtension({
    mountEdgelessHeader: (anchor, { model, std }) =>
      opts.mountPortal(
        anchor,
        <EdgelessEmbedSyncedDocHeader model={model} std={std} />,
      ),
  });

  return [noteExtension, syncedDocExtension];
}

/** Wires React-portaled Edgeless note and synced-doc block headers into Virgultum. */
export class EdgelessBlockHeaderConfigViewExtension extends ViewExtensionProvider<EdgelessBlockHeaderViewOptions> {
  override name = "header-config-view";
  override schema = viewOptionsSchema;

  override setup(
    context: ViewExtensionContext,
    options?: EdgelessBlockHeaderViewOptions,
  ): void {
    super.setup(context, options);
    if (!options) return;
    for (const ext of buildHeaderConfigExtensions(options)) {
      context.register(ext);
    }
  }
}
