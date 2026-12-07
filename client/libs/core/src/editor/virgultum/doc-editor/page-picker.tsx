// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import { useService, useServiceOptional } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import { computed, effect, signal } from "@preact/signals-core";
import {
  listSelectableEmbedTargets,
  type SelectableEmbedTarget,
} from "@virgultum/core/adapters";
import type { ReferenceParams } from "@virgultum/core/models";
import type {
  EditorDocumentPickerControls,
  EditorDocumentPickerState,
} from "@virgultum/core/services";
import type { BlockModel } from "@virgultum/core/store";
import type {
  LinkedMenuGroup,
  LinkedMenuItem,
} from "@virgultum/editor/widgets/linked-doc";
import { nanoid } from "nanoid";
import { useLayoutEffect, useRef, useState } from "react";
import { AtMenuConfigService } from "../../../modules/at-menu-config/services";
import { CoreDocEmbedProvider, DocsService } from "../../../modules/doc";
import { DocumentCustomPropertiesService } from "../../../modules/document-custom-properties";
import { GuardService } from "../../../modules/permissions";
import { TagService } from "../../../modules/tag";
import { WorkspaceService } from "../../../modules/workspace";
import { fuzzyMatchText } from "../../../utils/fuzzy-match";
import { EditorDocumentPicker } from "../../view-extensions/editor-view/editor-chrome/document-picker";
import { EmbedSectionInsertModal } from "../../view-extensions/editor-view/embed-target-picker";
import { bindFloatingAnchor } from "./page-floating-anchor";
import type { PageInteraction, PickerStart } from "./page-interaction";
import { resolveInsertParent } from "./page-slash-registry";
import {
  filterEmbedTargets,
  iconForEmbedTarget,
  parseWikilinkQuery,
} from "./wikilink-query";

export default function PagePicker({
  owner,
  start,
  root,
  close,
}: {
  owner: PageInteraction;
  start: PickerStart;
  root: HTMLElement;
  close: () => void;
}) {
  const t = useI18n();
  const config = useService(AtMenuConfigService);
  const guardService = useService(GuardService);
  const docsService = useService(DocsService);
  const customPropertiesService = useServiceOptional(
    DocumentCustomPropertiesService,
  );
  const tagService = useServiceOptional(TagService);
  const workspace = useService(WorkspaceService).workspace;
  const [controls, setControls] = useState<EditorDocumentPickerControls>();
  const [embedAnchor, setEmbedAnchor] = useState<BlockModel | null>(null);
  const holdingModalRef = useRef(false);
  useLayoutEffect(() => {
    const input = root.querySelector<HTMLElement>("[data-page-body]")!;
    const stop = new AbortController();
    const source = signal<{ query: string; groups: LinkedMenuGroup[] }>({
      query: "",
      groups: [],
    });
    const expanded = signal<number[]>([]);
    const keys = new Set<(e: KeyboardEvent) => void>();
    let request: AbortController | undefined,
      releaseAnchor: (() => void) | undefined;
    let selected: string | null = null,
      query: string | undefined,
      pending = false,
      composing = false;
    const rect = () =>
      document.getSelection()?.rangeCount
        ? document.getSelection()!.getRangeAt(0).getBoundingClientRect()
        : input.getBoundingClientRect();
    const resolve = <T,>(v: T | { readonly value: T }): T =>
      v !== null && typeof v === "object" && "value" in v ? v.value : (v as T);
    const snapshot = computed<EditorDocumentPickerState>(() => {
      const { groups, query } = source.value;
      const visible = groups.flatMap((g, index) => {
        if (resolve(g.hidden)) return [];
        const all = resolve(g.items),
          loading = !!resolve(g.loading),
          max = expanded.value.includes(index)
            ? all.length
            : (g.maxDisplay ?? all.length);
        if (!all.length && !loading && !g.emptyMessage) return [];
        const items = all.slice(0, max).map(({ key, action: _, ...item }) => ({
          ...item,
          id: `${index}:${key}`,
        }));
        if (all.length > max)
          items.push({
            id: `more:${index}`,
            name: resolve(g.overflowText) ?? "…",
            icon: "MoreHorizontalIcon",
          });
        return [
          {
            id: String(index),
            name: g.name,
            loading,
            emptyMessage: g.emptyMessage,
            items,
          },
        ];
      });
      const preferred = config.autoFocusedItemKey(groups, query) ?? selected;
      return {
        open: true,
        query,
        groups: visible,
        preferredId: visible
          .flatMap((g) => g.items)
          .find((i) => i.id.endsWith(`:${preferred}`))?.id,
      };
    });
    const cancel = () => {
      if (!stop.signal.aborted) {
        stop.abort();
        if (!holdingModalRef.current) close();
      }
    };
    const isWikilinkTrigger =
      start.trigger === "[[" ||
      start.trigger === "【【" ||
      start.trigger === "![[";
    const isEmbedTrigger = start.trigger === "![[";
    const isTagTrigger = start.trigger === "#";

    const resolveDocIdForQualifier = (docQuery: string): string | null => {
      if (!docQuery) return owner.store.id;
      void customPropertiesService?.ensureWorkspaceAliasesLoaded();
      const metas = workspace.docCollection.meta.docMetas;
      let bestId: string | null = null;
      let bestScore = -1;
      for (const meta of metas) {
        if (meta.trash) continue;
        if (guardService.can$("Doc_Read", meta.id).value === false) continue;
        const title = meta.title || "";
        const hit = fuzzyMatchText(title, docQuery);
        if (hit.matched && hit.score > bestScore) {
          bestScore = hit.score;
          bestId = meta.id;
        }
        const aliases = customPropertiesService?.getAliasesForDoc(meta.id) ?? [];
        for (const alias of aliases) {
          const aliasHit = fuzzyMatchText(alias, docQuery);
          if (aliasHit.matched && aliasHit.score > bestScore) {
            bestScore = aliasHit.score;
            bestId = meta.id;
          }
        }
      }
      return bestId;
    };

    const buildSubTargetGroup = (
      targetDocId: string,
      targetKind: "section" | "subtree",
      targetQuery: string,
      alias: string | undefined,
      capturedQuery: string,
      abortSignal: AbortSignal,
    ): LinkedMenuGroup => {
      const loading = signal(true);
      const targetsSignal = signal<SelectableEmbedTarget[]>([]);
      const provider = new CoreDocEmbedProvider(
        guardService,
        docsService,
        workspace,
      );
      const binding = provider.openReference(undefined, targetDocId);
      let releaseDoc: (() => void) | undefined;
      const stopEffect = effect(() => {
        const target = binding.target.value;
        const allowed = target?.access.readable(target.docId).value;
        if (!target || allowed !== true) {
          if (target === null || allowed === false) {
            loading.value = false;
            targetsSignal.value = [];
          }
          return;
        }
        void target.access
          .waitForLoaded(target.docId, abortSignal)
          .then(() => {
            if (abortSignal.aborted) return;
            const doc = target.collection.getDoc(target.docId);
            if (!doc) {
              loading.value = false;
              targetsSignal.value = [];
              return;
            }
            const storeOptions = { id: nanoid(), readonly: true };
            const readonlyStore = doc.getStore(storeOptions);
            releaseDoc = () => doc.removeStore(storeOptions);
            const snapshot = readonlyStore
              .getTransformer([])
              .docToSnapshot(readonlyStore);
            targetsSignal.value = snapshot?.blocks
              ? listSelectableEmbedTargets(snapshot.blocks)
              : [];
            loading.value = false;
          })
          .catch(() => {
            if (!abortSignal.aborted) {
              loading.value = false;
              targetsSignal.value = [];
            }
          });
      });

      const disposeSubTarget = () => {
        stopEffect();
        releaseDoc?.();
        releaseDoc = undefined;
        binding.dispose();
        provider.dispose();
      };
      if (abortSignal.aborted) disposeSubTarget();
      else
        abortSignal.addEventListener("abort", disposeSubTarget, { once: true });

      const items = computed<LinkedMenuItem[]>(() => {
        const ranked = filterEmbedTargets(
          targetsSignal.value,
          targetKind,
          targetQuery,
        );
        return ranked.slice(0, 20).map(({ target, highlights }) => {
          const params: ReferenceParams = {
            mode: "page",
            blockIds: [target.blockId],
            blockSelection: target.selectionKind,
          };
          const displayLabel = alias
            ? `${target.label} → ${alias}`
            : target.label;
          return {
            key: `sub:${target.selectionKind}:${target.blockId}`,
            name: displayLabel,
            icon: iconForEmbedTarget(target),
            highlights: alias ? undefined : highlights,
            action: () => {
              if (stop.signal.aborted) return;
              if (isEmbedTrigger) {
                owner.consumeEmbedPicker(
                  start,
                  capturedQuery,
                  targetDocId,
                  params,
                  alias,
                );
                cancel();
                return;
              }
              const insertFn = owner.consumePicker(start, capturedQuery);
              cancel();
              insertFn?.(targetDocId, "reference", {
                params,
                ...(alias ? { title: alias } : {}),
              });
            },
          };
        });
      });

      return {
        name:
          targetKind === "section"
            ? t["com.myoxus.wiki.embed.scope-sections"]()
            : t["com.myoxus.wiki.embed.scope-blocks"](),
        loading,
        items,
        maxDisplay: 12,
        emptyMessage: t["com.myoxus.cmdk.no-results"](),
      };
    };

    const refresh = () => {
      if (
        stop.signal.aborted ||
        holdingModalRef.current ||
        composing ||
        owner.isComposing ||
        pending
      )
        return;
      const current = owner.pickerRange(start);
      if (
        !current ||
        current.query.startsWith(" ") ||
        (isTagTrigger && /\s/.test(current.query))
      ) {
        cancel();
        return;
      }
      if (query === current.query) return;
      query = current.query;
      request?.abort();
      request = new AbortController();
      expanded.value = [];
      const captured = query;

      if (isTagTrigger) {
        if (!tagService) {
          cancel();
          return;
        }
        const docId = owner.store.id;
        const activeMetas = tagService.tagList.tagMetas$.value.filter(
          (meta) => !meta.archived && meta.name.trim().length > 0,
        );
        const assignedIds = new Set(
          docsService.list.doc$(docId).value?.tagIds$.value ?? [],
        );
        const trimmed = captured.trim();
        const ranked = activeMetas
          .flatMap((meta) => {
            if (!trimmed) {
              return [
                {
                  meta,
                  score: assignedIds.has(meta.id) ? 0 : 1,
                  highlights: undefined as
                    readonly (readonly [number, number])[] | undefined,
                },
              ];
            }
            const hit = fuzzyMatchText(meta.name, trimmed);
            if (!hit.matched) return [];
            return [
              {
                meta,
                score: hit.score + (assignedIds.has(meta.id) ? 0 : 10),
                highlights: hit.ranges,
              },
            ];
          })
          .sort(
            (a, b) =>
              b.score - a.score || a.meta.name.localeCompare(b.meta.name),
          );

        const tagItems: LinkedMenuItem[] = ranked.slice(0, 18).map((entry) => ({
          key: `tag:${entry.meta.id}`,
          name: `#${entry.meta.name}`,
          icon: "TagsIcon",
          highlights: entry.highlights?.map(([s, e]) => [s + 1, e + 1]),
          action: () => {
            if (stop.signal.aborted) return;
            owner.consumeTagPicker(start, captured);
            cancel();
            const entity = tagService.tagList.tags$.value.find(
              (candidate) => candidate.id === entry.meta.id,
            );
            if (!entity) return;
            void entity
              .tag(docId)
              .then(() => {
                notify({
                  title: t["com.myoxus.editor.inline-tag.added"]({
                    name: entry.meta.name,
                  }),
                });
              })
              .catch(() => {
                notify({ title: t["com.myoxus.no-permission"]() });
              });
          },
        }));

        const hasExactMatch = activeMetas.some(
          (meta) => meta.name.trim().toLowerCase() === trimmed.toLowerCase(),
        );
        const canCreateTag =
          trimmed.length > 0 &&
          !hasExactMatch &&
          guardService.can$("Doc_Update", docId).value !== false;

        const groups: LinkedMenuGroup[] = [];
        if (tagItems.length > 0 || !canCreateTag) {
          groups.push({
            name: t["Tags"](),
            items: tagItems,
            maxDisplay: 12,
            emptyMessage: t["com.myoxus.cmdk.no-results"](),
          });
        }
        if (canCreateTag) {
          groups.push({
            name: t["Create"](),
            items: [
              {
                key: `tag:create:${trimmed}`,
                name: t["com.myoxus.editor.inline-tag.create"]({
                  name: trimmed,
                }),
                icon: "PlusIcon",
                action: () => {
                  if (stop.signal.aborted) return;
                  owner.consumeTagPicker(start, captured);
                  cancel();
                  void tagService.tagList
                    .createTag(trimmed, "tag.blue")
                    .then((created) => created.tag(docId))
                    .then(() => {
                      notify({
                        title: t["com.myoxus.editor.inline-tag.added"]({
                          name: trimmed,
                        }),
                      });
                    })
                    .catch(() => {
                      notify({ title: t["com.myoxus.no-permission"]() });
                    });
                },
              },
            ],
          });
        }
        source.value = { query: trimmed, groups };
        return;
      }

      const parsed = isWikilinkTrigger ? parseWikilinkQuery(captured) : null;

      if (parsed?.hasTargetQualifier && parsed.targetKind !== "whole") {
        const targetDocId = resolveDocIdForQualifier(parsed.docQuery);
        if (targetDocId) {
          const subGroup = buildSubTargetGroup(
            targetDocId,
            parsed.targetKind,
            parsed.targetQuery,
            parsed.alias,
            captured,
            request.signal,
          );
          source.value = { query: parsed.targetQuery, groups: [subGroup] };
          return;
        }
      }

      const effectiveDocQuery = parsed ? parsed.docQuery : captured;
      const alias = parsed?.alias;
      let insert: ReturnType<PageInteraction["consumePicker"]>;
      const accept = () => {
        if (stop.signal.aborted) return;
        if (!isEmbedTrigger) {
          insert = owner.consumePicker(start, captured);
        }
        cancel();
      };
      const groups = config.pageGroups(
        effectiveDocQuery,
        accept,
        {
          anchorRect: rect,
          insertDocument: (id, options) => {
            if (isEmbedTrigger) {
              owner.consumeEmbedPicker(
                start,
                captured,
                id,
                options?.params,
                options?.title ?? alias,
              );
              return;
            }
            const mergedTitle = options?.title ?? alias;
            return insert?.(id, "reference", {
              ...options,
              ...(mergedTitle ? { title: mergedTitle } : {}),
            });
          },
          openEmbedSection: () => {
            if (stop.signal.aborted) return;
            const currentRange = owner.pickerRange(start);
            if (!currentRange) {
              cancel();
              return;
            }
            const anchorModel = currentRange.line.model;
            holdingModalRef.current = true;
            owner.consumePicker(start, captured);
            stop.abort();
            setControls(undefined);
            setEmbedAnchor(anchorModel);
          },
          insertMember: (id) => {
            accept();
            return insert?.(id, "mention");
          },
        },
        request.signal,
        start.trigger,
      );
      source.value = { query: effectiveDocQuery, groups };
    };
    const later = () => queueMicrotask(refresh);
    const opts = { signal: stop.signal };
    input.addEventListener(
      "keydown",
      (e) => {
        if (e.isComposing || composing) return;
        keys.forEach((k) => k(e));
        if (e.defaultPrevented) e.stopImmediatePropagation();
        else if (e.key === "Escape") {
          e.preventDefault();
          e.stopImmediatePropagation();
          cancel();
        }
      },
      { ...opts, capture: true },
    );
    input.addEventListener("beforeinput", later, opts);
    input.addEventListener(
      "compositionstart",
      () => {
        composing = true;
      },
      opts,
    );
    input.addEventListener(
      "compositionend",
      () => {
        composing = false;
        later();
      },
      opts,
    );
    document.addEventListener("selectionchange", later, opts);
    const control: EditorDocumentPickerControls = {
      input,
      getSnapshot: () => snapshot.value,
      subscribe: (f) => snapshot.subscribe(f),
      subscribeKeys: (f) => {
        keys.add(f);
        return () => {
          keys.delete(f);
        };
      },
      activate: (id) => {
        selected = id.slice(id.indexOf(":") + 1);
      },
      choose: (id) => {
        if (stop.signal.aborted || pending) return;
        refresh();
        if (stop.signal.aborted) return;
        const [group, ...key] = id.split(":");
        if (group === "more") {
          expanded.value = [...expanded.value, Number(key[0])];
          return;
        }
        const g = source.value.groups[Number(group)];
        if (!g || resolve(g.hidden)) return;
        const item = resolve(g.items).find((i) => i.key === key.join(":"));
        if (!item || item.disabled) return;
        pending = true;
        void Promise.resolve(item.action())
          .catch(console.error)
          .finally(() => {
            pending = false;
          });
      },
      cancel,
      setAnchor(el) {
        releaseAnchor?.();
        if (!el || stop.signal.aborted) return;
        releaseAnchor = bindFloatingAnchor(
          { contextElement: input, getBoundingClientRect: rect },
          el,
          { minWidth: 1 },
        );
      },
    };
    refresh();
    if (!stop.signal.aborted) setControls(control);
    return () => {
      stop.abort();
      request?.abort();
      releaseAnchor?.();
      keys.clear();
    };
  }, [
    owner,
    start,
    root,
    close,
    config,
    customPropertiesService,
    docsService,
    guardService,
    t,
    tagService,
    workspace,
  ]);
  if (embedAnchor) {
    const store = embedAnchor.store;
    return (
      <EmbedSectionInsertModal
        currentDocId={store.id}
        insert={(pageId, params) => {
          const target = resolveInsertParent(
            store,
            embedAnchor,
            "myoxus:embed-synced-doc",
          );
          if (target && !store.readonly) {
            store.captureSync();
            store.transact(() => {
              store.addBlock(
                "myoxus:embed-synced-doc",
                {
                  pageId,
                  ...(params ? { params } : {}),
                },
                target.parent,
                target.index + 1,
              );
            });
            store.captureSync();
          }
          holdingModalRef.current = false;
          setEmbedAnchor(null);
          close();
        }}
        close={() => {
          holdingModalRef.current = false;
          setEmbedAnchor(null);
          close();
        }}
      />
    );
  }
  return controls ? <EditorDocumentPicker controls={controls} /> : null;
}
