// SPDX-License-Identifier: AGPL-3.0-or-later

import { DocsService } from "@myoxus/core/modules/doc";
import { DocSummaryService } from "@myoxus/core/modules/doc-summary";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { RefreshCwIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import {
  AspectRatio,
  Box,
  DocumentExcerptPreview,
  type DocumentExcerptBlock,
  type DocumentExcerptDocument,
  type DocumentExcerptListItem,
  type DocumentExcerptSpan,
  IconButton,
  MediaPreviewFrame,
  Stack,
  Text,
  observeIntersection,
} from "@myoxus/ui-facade";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  buildPreviewExcerptCacheKey,
  getCachedPagePreviewExcerpt,
  requestPagePreviewExcerpt,
  setCachedPagePreviewExcerpt,
} from "./server-page-preview-request";

type ExcerptState = {
  identity: object;
  status: "ready" | "empty" | "unsupported" | "failed" | "unavailable";
  excerpt?: DocumentExcerptDocument;
  revision?: string | null;
};

const PREFETCH_ROOT_MARGIN = "320px 0px";

/**
 * Subscribe to the legacy serial cloud-summary fallback only when structured
 * preview excerpts are unsupported (e.g. Edgeless) or failed, avoiding serial
 * `workspace.doc.summary` GraphQL requests for every normal Page card.
 */
function ServerPagePreviewSummaryFallback({
  docTitle,
  pageId,
}: {
  docTitle: string | null | undefined;
  pageId: string;
}) {
  const summaries = useService(DocSummaryService);
  const summary$ = useMemo(
    () => LiveData.from(summaries.watchDocSummary(pageId, "cloud"), null),
    [summaries, pageId],
  );
  const summary = useLiveData(summary$);
  const normalizedSummary = summary?.trim();
  const normalizedTitle = docTitle?.trim();
  const visibleSummary =
    normalizedSummary &&
    (!normalizedTitle ||
      normalizedSummary.toLocaleLowerCase() !==
        normalizedTitle.toLocaleLowerCase())
      ? normalizedSummary
      : null;

  if (!visibleSummary) return null;
  return (
    <Text lineClamp={2} ta="center">
      {visibleSummary}
    </Text>
  );
}

const TEMPLATE_TOKEN_PATTERN = /\{\{\s*([^{}]+?)\s*\}\}/gu;
const PREVIEW_SAMPLE_DATE = new Date("2026-03-19T09:30:00Z");

/**
 * Replaces raw template placeholder tokens and repeated unset-value table cells
 * inside read-only template catalog card excerpts so preview cards stay clean.
 */
export function sanitizeTemplatePreviewExcerpt(
  excerpt: DocumentExcerptDocument,
  options: {
    locale: string;
    workspaceName: string;
    notSetLabel: string;
  },
): DocumentExcerptDocument {
  const { locale, workspaceName, notSetLabel } = options;
  const isGerman = locale.toLocaleLowerCase().startsWith("de");
  const dateLong = new Intl.DateTimeFormat(locale, {
    dateStyle: "long",
  }).format(PREVIEW_SAMPLE_DATE);
  const dateShort = new Intl.DateTimeFormat(locale, {
    dateStyle: "medium",
  }).format(PREVIEW_SAMPLE_DATE);
  const dateTime = new Intl.DateTimeFormat(locale, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(PREVIEW_SAMPLE_DATE);
  const unsetTokens = Array.from(
    new Set(
      [
        notSetLabel.trim(),
        "Nicht gesetzt",
        "Not set",
        "Non défini",
        "Sin definir",
      ].filter((label) => label.length > 0),
    ),
  );
  const escapedUnset = unsetTokens
    .map((label) => label.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&"))
    .join("|");
  const unsetRunPattern = new RegExp(
    `(?:${escapedUnset})(?:[\\s·/–,-]+(?:${escapedUnset}))*`,
    "giu",
  );
  const repeatedDashRunPattern = /–(?:[\s·/–,-]+–)+/gu;

  const replaceTokens = (value: string): string =>
    value
      .replace(TEMPLATE_TOKEN_PATTERN, (_match, rawKey: string) => {
        const key = rawKey.trim().toLowerCase();
        if (key === "workspace.name" || key.endsWith("workspace_name")) {
          return workspaceName;
        }
        if (
          key === "creator.name" ||
          key === "actor.name" ||
          key.endsWith(".author") ||
          key.endsWith(".owner")
        ) {
          return "Alex Rivera";
        }
        if (key === "date_long" || key === "today_long") return dateLong;
        if (
          key === "document.created_at.datetime" ||
          key.endsWith(".datetime")
        ) {
          return dateTime;
        }
        if (key === "date" || key === "date_short" || key === "today") {
          return dateShort;
        }
        if (key === "week" || key === "calendar.iso_week") {
          return isGerman ? "KW 12" : "W12";
        }
        if (key === "calendar.iso_week_year") return "2026-W12";
        if (key === "year" || key === "calendar.year") return "2026";
        return "…";
      })
      .replace(unsetRunPattern, "–")
      .replace(repeatedDashRunPattern, "–");

  const mapSpans = (spans: DocumentExcerptSpan[]): DocumentExcerptSpan[] => {
    const mapped = spans.map((span) => ({
      ...span,
      text: replaceTokens(span.text),
    }));
    const joined = mapped
      .map((span) => span.text)
      .join("")
      .trim();
    if (/^–(?:[\s·/–,-]+–)*$/u.test(joined)) {
      return [{ text: "–" }];
    }
    return mapped;
  };

  const mapListItem = (
    item: DocumentExcerptListItem,
  ): DocumentExcerptListItem => ({
    ...item,
    text: mapSpans(item.text),
    ...(item.children ? { children: item.children.map(mapBlock) } : undefined),
  });

  const mapBlock = (block: DocumentExcerptBlock): DocumentExcerptBlock => {
    switch (block.kind) {
      case "paragraph":
      case "heading":
      case "quote":
        return { ...block, text: mapSpans(block.text) };
      case "callout":
        return {
          ...block,
          ...(block.title !== undefined
            ? { title: replaceTokens(block.title) }
            : undefined),
          ...(block.text ? { text: mapSpans(block.text) } : undefined),
          ...(block.children
            ? { children: block.children.map(mapBlock) }
            : undefined),
        };
      case "footnote":
        return {
          ...block,
          label: replaceTokens(block.label),
          ...(block.children
            ? { children: block.children.map(mapBlock) }
            : undefined),
        };
      case "list":
        return { ...block, items: block.items.map(mapListItem) };
      case "code":
        return { ...block, lines: block.lines.map(replaceTokens) };
      case "table":
        return {
          ...block,
          rows: block.rows.map((row) => row.map((cell) => mapSpans(cell))),
        };
      case "toc":
        return { ...block, title: replaceTokens(block.title) };
      case "bookmark":
        return { ...block, label: replaceTokens(block.label) };
      default:
        return block;
    }
  };

  return {
    ...excerpt,
    title: replaceTokens(excerpt.title),
    blocks: excerpt.blocks.map(mapBlock),
  };
}

export function ServerPagePreview({
  pageId,
  fill = false,
  inventoryPreview,
  sanitizeTemplatePlaceholders = false,
}: {
  pageId: string;
  fill?: boolean;
  inventoryPreview?: "grid" | "masonry";
  sanitizeTemplatePlaceholders?: boolean;
}) {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const account = useLiveData(server?.account$ ?? null);
  const config = useLiveData(server?.config$ ?? null);
  const docs = useService(DocsService);
  const doc = useLiveData(
    useMemo(() => docs.list.doc$(pageId), [docs, pageId]),
  );
  const trashed = useLiveData(doc?.trash$ ?? null);
  const docTitle = useLiveData(doc?.title$ ?? null);
  const updatedAt = useLiveData(doc?.updatedAt$ ?? null);
  const guard = useService(GuardService);
  const canRead = useLiveData(
    useMemo(() => guard.can$("Doc_Read", pageId), [guard, pageId]),
  );
  const element = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  const [revision, setRevision] = useState(0);
  const allowed = !!doc && !trashed && canRead !== false && !!account;
  const cacheKey =
    allowed && account
      ? buildPreviewExcerptCacheKey({
          accountId: account.id,
          workspaceId: workspace.id,
          docId: pageId,
          updatedAt,
          revision,
        })
      : null;
  const identity = useMemo(
    () => ({
      server,
      accountId: account?.id,
      workspaceId: workspace.id,
      pageId,
      updatedAt,
      revision,
      allowed,
      preview: config?.preview,
    }),
    [
      server,
      account?.id,
      workspace.id,
      pageId,
      updatedAt,
      revision,
      allowed,
      config?.preview,
    ],
  );

  // Synchronous L1 hit avoids any loading flash when remounting cards or
  // navigating back to All Content for the same authorized identity.
  const cachedResult =
    server && cacheKey
      ? getCachedPagePreviewExcerpt(server, cacheKey)
      : undefined;

  const [state, setState] = useState<ExcerptState | undefined>(() =>
    cachedResult
      ? {
          identity,
          status: cachedResult.state,
          ...(cachedResult.state === "ready"
            ? { excerpt: cachedResult.excerpt, revision: cachedResult.revision }
            : {}),
        }
      : undefined,
  );
  const ownedState = useRef<ExcerptState | undefined>(state);

  useEffect(() => {
    if (!element.current) return;
    return observeIntersection(
      element.current,
      (entry) => setVisible(entry.isIntersecting),
      { rootMargin: PREFETCH_ROOT_MARGIN },
    );
  }, []);

  useEffect(() => {
    // Observe existing storage notifications without acquiring a document store
    // or increasing its synchronization/indexing priority.
    return workspace.engine.doc.storage.subscribeDocUpdate((update) => {
      if (update.docId === pageId) setRevision((value) => value + 1);
    });
  }, [workspace, pageId]);

  useEffect(() => {
    let syncing = false;
    const subscription = workspace.engine.doc
      .docState$(pageId)
      .subscribe((docState) => {
        if (syncing && docState.synced) setRevision((value) => value + 1);
        syncing = docState.syncing;
      });
    return () => subscription.unsubscribe();
  }, [workspace, pageId]);

  useEffect(() => {
    // An image upload may finish after the document referencing it was pushed.
    // Reuse the upload owner's completion signal rather than polling previews.
    let uploading = 0;
    const subscription = workspace.engine.blob.state$.subscribe((blobState) => {
      if (uploading > 0 && blobState.uploading === 0)
        setRevision((value) => value + 1);
      uploading = blobState.uploading;
    });
    return () => subscription.unsubscribe();
  }, [workspace]);

  useEffect(() => {
    return () => {
      ownedState.current = undefined;
    };
  }, [identity]);

  useEffect(() => {
    if (!visible || !allowed || !server || !config?.preview || !cacheKey) {
      return;
    }
    if (ownedState.current?.identity === identity) return;
    const warm = getCachedPagePreviewExcerpt(server, cacheKey);
    if (warm) {
      const next: ExcerptState = {
        identity,
        status: warm.state,
        ...(warm.state === "ready"
          ? { excerpt: warm.excerpt, revision: warm.revision }
          : {}),
      };
      ownedState.current = next;
      setState(next);
      return;
    }

    const controller = new AbortController();
    setState(undefined);
    void requestPagePreviewExcerpt(
      server,
      workspace.id,
      pageId,
      config.preview,
      controller.signal,
    )
      .then((result) => {
        if (controller.signal.aborted) return;
        setCachedPagePreviewExcerpt(server, cacheKey, result);
        const next: ExcerptState = {
          identity,
          status: result.state,
          ...(result.state === "ready"
            ? { excerpt: result.excerpt, revision: result.revision }
            : {}),
        };
        ownedState.current = next;
        setState(next);
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return;
        console.warn("Document preview excerpt request failed", { error });
        const next: ExcerptState = { identity, status: "failed" };
        ownedState.current = next;
        setState(next);
      });
    return () => {
      controller.abort();
    };
  }, [
    allowed,
    cacheKey,
    config?.preview,
    identity,
    pageId,
    server,
    visible,
    workspace.id,
  ]);

  // A recycled card must never render another account/document's previous
  // excerpt, including the render before the old effect has been cleaned up.
  const current: ExcerptState | undefined = !allowed
    ? undefined
    : state?.identity === identity
      ? state
      : cachedResult
        ? {
            identity,
            status: cachedResult.state,
            ...(cachedResult.state === "ready"
              ? {
                  excerpt: cachedResult.excerpt,
                  revision: cachedResult.revision,
                }
              : {}),
          }
        : undefined;

  const status =
    !allowed || !config?.preview
      ? "unavailable"
      : (current?.status ?? "loading");

  const fallbackContent = (
    <Stack align="center" gap="xs" justify="center" miw={0} p="sm">
      <Text ta="center">
        {status === "loading"
          ? t.Loading()
          : status === "empty"
            ? t["com.myoxus.selectPage.empty"]()
            : status === "unsupported"
              ? t["com.myoxus.edgelessMode"]()
              : t["com.myoxus.common.preview-unavailable"]()}
      </Text>
      {allowed && (status === "unsupported" || status === "failed") ? (
        <ServerPagePreviewSummaryFallback docTitle={docTitle} pageId={pageId} />
      ) : null}
      {status === "failed" ? (
        <IconButton
          aria-label={t.Retry()}
          tooltip={t.Retry()}
          icon={<RefreshCwIcon />}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            setRevision((value) => value + 1);
          }}
        />
      ) : null}
    </Stack>
  );

  const workspaceName = useLiveData(workspace.name$ ?? null)?.trim();
  const rawReadyExcerpt =
    current?.status === "ready" && current.excerpt ? current.excerpt : null;
  const notSetLabel = t["com.myoxus.document-metadata.value.not-set"]();
  const readyExcerpt = useMemo(() => {
    if (!rawReadyExcerpt || !sanitizeTemplatePlaceholders) {
      return rawReadyExcerpt;
    }
    return sanitizeTemplatePreviewExcerpt(rawReadyExcerpt, {
      locale: t.language,
      workspaceName: workspaceName || t["com.myoxus.settings.workspace"](),
      notSetLabel,
    });
  }, [
    notSetLabel,
    rawReadyExcerpt,
    sanitizeTemplatePlaceholders,
    t,
    workspaceName,
  ]);

  return (
    <Box
      ref={element}
      flex={fill && !inventoryPreview ? "1 1 0" : undefined}
      mih={fill && !inventoryPreview ? 0 : undefined}
      data-page-preview={status}
      data-doc-id={pageId}
    >
      {inventoryPreview ? (
        readyExcerpt ? (
          <DocumentExcerptPreview
            excerpt={readyExcerpt}
            mode={inventoryPreview}
          />
        ) : (
          <AspectRatio ratio={640 / 400}>{fallbackContent}</AspectRatio>
        )
      ) : (
        <MediaPreviewFrame
          aspectRatio="640 / 400"
          fit={readyExcerpt ? "cover" : "contain"}
          fill={fill}
        >
          {readyExcerpt ? (
            <DocumentExcerptPreview excerpt={readyExcerpt} mode="fill" />
          ) : (
            fallbackContent
          )}
        </MediaPreviewFrame>
      )}
    </Box>
  );
}
