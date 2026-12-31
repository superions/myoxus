// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DocsService } from "@myoxus/core/modules/doc";
import { DocSummaryService } from "@myoxus/core/modules/doc-summary";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import { Box, observeIntersection } from "@myoxus/ui-facade";
import type { Store as VirgultumStore } from "@virgultum/editor/store";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";

import { ServerPagePreview } from "./server-page-preview";

const CHAR_LIMIT = 150;
const BLOCK_LIMIT = 30;

/** Extracts a bounded plain-text snippet from a loaded Virgultum document store. */
export function getPagePreviewText(store: VirgultumStore): string {
  if (!store.root) return "";
  const parts: string[] = [];
  const queue = [store.root];
  let chars = CHAR_LIMIT;
  let blocks = BLOCK_LIMIT;
  while (queue.length > 0 && chars > 0 && blocks-- > 0) {
    if (parts.join(" ").trim().length >= CHAR_LIMIT) break;
    const node = queue.shift();
    if (!node || node.flavour === "myoxus:surface") continue;
    if (node.children?.length) queue.unshift(...node.children);
    if (node.role !== "content") continue;
    const chunk = node.text
      ? node.text.toString()
      : node.flavour.split("myoxus:")[1]
        ? `[${node.flavour.split("myoxus:")[1]}]`
        : "";
    if (chunk) {
      chars -= chunk.length;
      parts.push(chunk);
    }
  }
  return parts.join(" ").trim().slice(0, CHAR_LIMIT);
}

/** Reactive hook tracking plain-text snippet changes on an open Virgultum store. */
export function useVirgultumPagePreview(store: VirgultumStore | null): string {
  const [preview, setPreview] = useState<string>(() =>
    store ? getPagePreviewText(store) : "",
  );
  useEffect(() => {
    if (!store) {
      setPreview("");
      return;
    }
    const sync = () => setPreview(getPagePreviewText(store));
    const subs = [
      store.slots.ready.subscribe(sync),
      store.slots.blockUpdated.subscribe(sync),
    ];
    sync();
    return () => subs.forEach((s) => s.unsubscribe());
  }, [store]);
  return preview;
}

type PreviewFallbackSlots = {
  edgelessFallback?: ReactNode;
  emptyFallback?: ReactNode;
  fallback?: ReactNode;
};

type PreviewSourceOptions = {
  enableLocalTextFallback?: boolean;
  fill?: boolean;
  inventoryPreview?: "grid" | "masonry";
  pageId: string;
  variant?: "image" | "text";
  visibleListSnippet?: boolean;
};

export type PagePreviewProps = PreviewFallbackSlots & PreviewSourceOptions;

function TextPreview(p: PagePreviewProps) {
  const {
    pageId,
    enableLocalTextFallback = false,
    visibleListSnippet = false,
  } = p;
  const docsService = useService(DocsService);
  const summaries = useService(DocSummaryService);
  const rec = useLiveData(
    useMemo(() => docsService.list.doc$(pageId), [docsService, pageId]),
  );
  const primaryMode = useLiveData(rec?.primaryMode$ ?? null) ?? undefined;
  const confirmedEditorKind = useLiveData(rec?.confirmedEditorKind$ ?? null);
  const summary = useLiveData(
    useMemo(
      () =>
        LiveData.from(
          visibleListSnippet
            ? summaries.watchVisibleListSnippet(pageId)
            : summaries.watchDocSummary(pageId),
          null,
        ),
      [pageId, summaries, visibleListSnippet],
    ),
  );
  const snippetSettled = useLiveData(
    useMemo(
      () =>
        visibleListSnippet &&
        typeof summaries.watchVisibleListSnippetSettled === "function"
          ? summaries.watchVisibleListSnippetSettled(pageId)
          : null,
      [pageId, summaries, visibleListSnippet],
    ),
  );
  const needLocal =
    enableLocalTextFallback &&
    summary === "" &&
    confirmedEditorKind === "standard" &&
    primaryMode === "page";
  const [store, setStore] = useState<VirgultumStore | null>(null);
  useEffect(() => {
    if (!needLocal) return setStore(null);
    const opened = docsService.open(pageId);
    if (!opened) return setStore(null);
    setStore(opened.doc.virgultumDoc);
    return () => opened.release();
  }, [docsService, needLocal, pageId]);
  const localSnippet = useVirgultumPagePreview(store);
  if (summary === null || summary === undefined) {
    return visibleListSnippet && snippetSettled === true
      ? p.emptyFallback
      : p.fallback;
  }
  if (primaryMode === "edgeless" || primaryMode === "presentation")
    return p.edgelessFallback ?? p.emptyFallback;
  return summary === "" ? localSnippet || p.emptyFallback : summary;
}

function LazyTextPreview(p: PagePreviewProps) {
  const ref = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (visible || !ref.current) return;
    return observeIntersection(ref.current, (e) => {
      if (e.isIntersecting) {
        setVisible(true);
      }
    });
  }, [visible]);
  return (
    <Box component="span" ref={ref}>
      {visible ? <TextPreview {...p} /> : p.fallback}
    </Box>
  );
}

/** Dispatches server-rendered image previews and local/summary text snippets for Explorer items. */
export function PagePreview(p: PagePreviewProps) {
  const ws = useService(WorkspaceService).workspace;
  if (p.variant === "image" && ws.flavour !== "local") {
    return (
      <ServerPagePreview
        pageId={p.pageId}
        fill={p.fill}
        inventoryPreview={p.inventoryPreview}
      />
    );
  }
  return p.visibleListSnippet ? (
    <LazyTextPreview {...p} />
  ) : (
    <TextPreview {...p} />
  );
}
