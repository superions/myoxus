// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { DocService, DocsService } from "@myoxus/core/modules/doc";
import { DocLinksService } from "@myoxus/core/modules/doc-link";
import { HighlightText } from "@myoxus/core/modules/quicksearch";
import {
  GraphQLService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import {
  WorkbenchLink,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  type DocumentUnlinkedMentionsQuery,
  documentUnlinkedMentionsQuery,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { LinkIcon, SplitViewIcon } from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import {
  Alert,
  Badge,
  Box,
  Button,
  EmptyState,
  Group,
  IconButton,
  Loading,
  MyoxusText,
  Stack,
  SurfaceListItem,
  notify,
} from "@myoxus/ui-facade";
import type { Store } from "@virgultum/core/store";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

export type DocumentUnlinkedMentionItem = NonNullable<
  DocumentUnlinkedMentionsQuery["workspace"]
>["documentUnlinkedMentions"][number];

const MUTABLE_MENTION_FLAVOURS = new Set([
  "myoxus:paragraph",
  "myoxus:list",
  "myoxus:callout",
]);

const SKIP_INLINE_ATTR_KEYS = [
  "reference",
  "link",
  "code",
  "latex",
  "mention",
  "documentField",
  "footnote",
  "annotation",
] as const;

function isWordCharacter(char: string | undefined): boolean {
  if (!char) return false;
  return /[\p{L}\p{N}_]/u.test(char);
}

/**
 * Finds the first case-insensitive Unicode word-boundary occurrence of `term`
 * inside `text`, matching server-side `find_unlinked_mention_in_text`.
 */
export function findWordBoundaryMentionRange(
  text: string,
  term: string,
): { readonly start: number; readonly length: number } | null {
  const needle = term.trim();
  if (!needle || !text) return null;
  const lowerText = text.toLocaleLowerCase();
  const lowerNeedle = needle.toLocaleLowerCase();
  let searchFrom = 0;
  while (searchFrom <= lowerText.length - lowerNeedle.length) {
    const idx = lowerText.indexOf(lowerNeedle, searchFrom);
    if (idx === -1) return null;
    const before = idx > 0 ? text[idx - 1] : undefined;
    const after =
      idx + needle.length < text.length ? text[idx + needle.length] : undefined;
    if (!isWordCharacter(before) && !isWordCharacter(after)) {
      return { start: idx, length: needle.length };
    }
    searchFrom = idx + 1;
  }
  return null;
}

/**
 * Replaces the first plain-text word-boundary occurrence of `matchedTerm` in a
 * mutable body block of `store` with an inline `LinkedPage` reference to
 * `targetDocId`. Skips document titles, code blocks, fixed text, and existing
 * inline links/references.
 */
export function linkFirstUnlinkedMentionInStore(
  store: Store,
  matchedTerm: string,
  targetDocId: string,
): boolean {
  if (store.readonly) return false;
  for (const model of Object.values(store.blocks.peek()).map((b) => b.model)) {
    if (!MUTABLE_MENTION_FLAVOURS.has(model.flavour)) continue;
    if (store.hasFixedText(model)) continue;
    const text = model.text;
    if (!text) continue;
    const yText = text.yText;
    const delta = yText.toDelta() as Array<{
      insert?: unknown;
      attributes?: Record<string, unknown>;
    }>;
    let offset = 0;
    for (const op of delta) {
      if (typeof op.insert !== "string") {
        offset += 1;
        continue;
      }
      const attrs = op.attributes ?? {};
      const blocked = SKIP_INLINE_ATTR_KEYS.some(
        (key) => attrs[key] !== undefined && attrs[key] !== false,
      );
      if (!blocked) {
        const range = findWordBoundaryMentionRange(op.insert, matchedTerm);
        if (range) {
          const absoluteStart = offset + range.start;
          store.captureSync();
          store.transact(() => {
            yText.delete(absoluteStart, range.length);
            yText.insert(absoluteStart, " ", {
              reference: {
                type: "LinkedPage",
                pageId: targetDocId,
              },
            });
          });
          store.captureSync();
          return true;
        }
      }
      offset += op.insert.length;
    }
  }
  return false;
}

export interface DocumentUnlinkedMentionsState {
  readonly mentions: readonly DocumentUnlinkedMentionItem[];
  readonly count: number | undefined;
  readonly loading: boolean;
  readonly error: string | null;
  readonly refresh: () => void;
  readonly removeMention: (sourceExternalId: string) => void;
}

export function useDocumentUnlinkedMentions(
  enabled = true,
): DocumentUnlinkedMentionsState {
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const workspaceServer = useServiceOptional(WorkspaceServerService);
  const docService = useServiceOptional(DocService);
  const docId = docService?.doc.id;

  const [mentions, setMentions] = useState<
    readonly DocumentUnlinkedMentionItem[]
  >([]);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [epoch, setEpoch] = useState(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const refresh = useCallback(() => {
    setEpoch((prev) => prev + 1);
  }, []);

  const removeMention = useCallback((sourceExternalId: string) => {
    setMentions((prev) =>
      prev.filter((item) => item.sourceExternalId !== sourceExternalId),
    );
  }, []);

  useEffect(() => {
    const gql = workspaceServer?.server?.scope.get(GraphQLService);
    if (
      !enabled ||
      !workspace ||
      workspace.flavour === "local" ||
      !gql ||
      !docId
    ) {
      setMentions([]);
      setLoaded(false);
      setLoading(false);
      setError(null);
      return;
    }

    const abort = new AbortController();
    setLoading(true);
    setError(null);

    void gql
      .gql({
        query: documentUnlinkedMentionsQuery,
        variables: {
          workspaceId: workspace.id,
          docId,
          limit: 50,
        },
        context: { signal: abort.signal },
      })
      .then((res) => {
        if (!mountedRef.current || abort.signal.aborted) return;
        setMentions(res.workspace?.documentUnlinkedMentions ?? []);
        setLoaded(true);
      })
      .catch((err: unknown) => {
        if (!mountedRef.current || abort.signal.aborted) return;
        setError(err instanceof Error ? err.message : String(err));
        setLoaded(true);
      })
      .finally(() => {
        if (mountedRef.current && !abort.signal.aborted) {
          setLoading(false);
        }
      });

    return () => abort.abort();
  }, [docId, enabled, epoch, workspace, workspaceServer]);

  return {
    mentions,
    count: enabled && loaded ? mentions.length : undefined,
    loading,
    error,
    refresh,
    removeMention,
  };
}

function UnlinkedMentionRow({
  mention,
  linking,
  onLink,
}: {
  mention: DocumentUnlinkedMentionItem;
  linking: boolean;
  onLink: (mention: DocumentUnlinkedMentionItem) => void;
}) {
  const t = useI18n();
  const canEditSource = useGuard("Doc_Update", mention.sourceExternalId);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;

  const targetRoute = {
    pathname: `/${mention.sourceExternalId}`,
    search: `?find=${encodeURIComponent(mention.matchedTerm)}`,
    hash: "",
  };

  return (
    <SurfaceListItem
      component="article"
      appearance="card"
      density="compact"
      layout="column"
      fullWidth
      data-testid={`document-unlinked-mention-${mention.sourceExternalId}`}
    >
      <Stack miw={0} w="100%">
        <Group justify="space-between" wrap="nowrap" miw={0}>
          <Box miw={0} flex={1}>
            <WorkbenchLink to={targetRoute}>
              <MyoxusText typographySlot="body-strong" truncate>
                {mention.sourceTitle || t["Untitled"]()}
              </MyoxusText>
            </WorkbenchLink>
          </Box>
          {workbench ? (
            <IconButton
              size="sm"
              aria-label={t[
                "com.myoxus.peek-view-controls.open-doc-in-split-view"
              ]()}
              tooltip={t[
                "com.myoxus.peek-view-controls.open-doc-in-split-view"
              ]()}
              icon={<SplitViewIcon />}
              onClick={() =>
                workbench.openDoc(mention.sourceExternalId, { at: "beside" })
              }
              data-testid={`document-unlinked-open-split-${mention.sourceExternalId}`}
            />
          ) : null}
        </Group>

        {mention.snippet ? (
          <Box miw={0}>
            <WorkbenchLink to={targetRoute}>
              <MyoxusText tone="secondary" typographySlot="body-small">
                <HighlightText
                  text={mention.snippet}
                  highlight={mention.matchedTerm}
                  truncate={false}
                />
              </MyoxusText>
            </WorkbenchLink>
          </Box>
        ) : null}

        <Group justify="space-between" wrap="wrap" miw={0}>
          <Box miw={0} flex="1 1 auto">
            <Badge tone="info" truncate>
              {mention.matchCount > 1
                ? `${mention.matchedTerm} ×${mention.matchCount}`
                : mention.matchedTerm}
            </Badge>
          </Box>
          {canEditSource ? (
            <Button
              type="button"
              variant="secondary"
              prefix={<LinkIcon />}
              disabled={linking}
              loading={linking}
              onClick={() => onLink(mention)}
              data-testid={`document-unlinked-link-${mention.sourceExternalId}`}
            >
              {t["com.myoxus.document-links.unlinked.link-action"]()}
            </Button>
          ) : null}
        </Group>
      </Stack>
    </SurfaceListItem>
  );
}

export interface DocumentUnlinkedMentionsListProps {
  readonly mentions: readonly DocumentUnlinkedMentionItem[];
  readonly loading: boolean;
  readonly error: string | null;
  readonly filterQuery?: string;
  readonly onRefresh: () => void;
  readonly onMentionLinked: (sourceExternalId: string) => void;
}

export function DocumentUnlinkedMentionsList({
  mentions,
  loading,
  error,
  filterQuery = "",
  onRefresh,
  onMentionLinked,
}: DocumentUnlinkedMentionsListProps) {
  const t = useI18n();
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const docsService = useServiceOptional(DocsService);
  const docService = useServiceOptional(DocService);
  const docLinksService = useServiceOptional(DocLinksService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const [linkingId, setLinkingId] = useState<string | null>(null);
  const refreshTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (refreshTimerRef.current) clearTimeout(refreshTimerRef.current);
    },
    [],
  );

  const normalizedQuery = filterQuery.trim().toLocaleLowerCase();
  const filteredMentions = useMemo(() => {
    if (!normalizedQuery) return mentions;
    return mentions.filter((item) =>
      [item.sourceTitle, item.matchedTerm, item.snippet]
        .filter(Boolean)
        .some((value) =>
          value.toLocaleLowerCase().includes(normalizedQuery),
        ),
    );
  }, [mentions, normalizedQuery]);

  const handleLinkMention = useCallback(
    async (mention: DocumentUnlinkedMentionItem) => {
      const targetDocId = docService?.doc.id;
      if (!workspace || !docsService || !targetDocId) return;
      setLinkingId(mention.sourceExternalId);
      let release: (() => void) | undefined;
      try {
        const opened = docsService.open(mention.sourceExternalId);
        if (!opened) {
          workbench?.open(
            `/${mention.sourceExternalId}?find=${encodeURIComponent(mention.matchedTerm)}`,
          );
          return;
        }
        release = opened.release;
        const abort = new AbortController();
        const timeout = setTimeout(() => abort.abort(), 10_000);
        try {
          await workspace.engine.doc.waitForDocLoaded(
            mention.sourceExternalId,
            abort.signal,
          );
        } finally {
          clearTimeout(timeout);
        }

        const linked = linkFirstUnlinkedMentionInStore(
          opened.doc.virgultumDoc,
          mention.matchedTerm,
          targetDocId,
        );
        if (linked) {
          onMentionLinked(mention.sourceExternalId);
          notify.success({
            title: t["com.myoxus.document-links.unlinked.linked-toast"]({
              title: mention.sourceTitle || t["Untitled"](),
            }),
          });
          if (refreshTimerRef.current) clearTimeout(refreshTimerRef.current);
          refreshTimerRef.current = setTimeout(() => {
            docLinksService?.backlinks.revalidateFromCloud();
            onRefresh();
          }, 1500);
        } else {
          workbench?.open(
            `/${mention.sourceExternalId}?find=${encodeURIComponent(mention.matchedTerm)}`,
          );
          notify({
            title: t["com.myoxus.document-links.unlinked.open-fallback"](),
          });
        }
      } catch {
        notify.error({
          title: t["com.myoxus.common.operation-failed"](),
        });
      } finally {
        release?.();
        setLinkingId(null);
      }
    },
    [
      docLinksService,
      docService,
      docsService,
      onMentionLinked,
      onRefresh,
      t,
      workbench,
      workspace,
    ],
  );

  if (loading && mentions.length === 0) {
    return <Loading />;
  }

  if (error && mentions.length === 0) {
    return (
      <Alert title={t["com.myoxus.common.operation-failed"]()}>
        <Button type="button" onClick={onRefresh}>
          {t["Retry"]()}
        </Button>
      </Alert>
    );
  }

  if (mentions.length === 0) {
    return (
      <EmptyState
        title={t["com.myoxus.document-links.unlinked.empty.title"]()}
        description={t[
          "com.myoxus.document-links.unlinked.empty.description"
        ]()}
      />
    );
  }

  if (filteredMentions.length === 0) {
    return (
      <EmptyState
        title={t["com.myoxus.editCollection.rules.empty.noResults"]()}
      />
    );
  }

  return (
    <Stack data-testid="document-links-unlinked-list">
      {filteredMentions.map((mention) => (
        <UnlinkedMentionRow
          key={mention.sourceExternalId}
          mention={mention}
          linking={linkingId === mention.sourceExternalId}
          onLink={(item) => void handleLinkMention(item)}
        />
      ))}
    </Stack>
  );
}
