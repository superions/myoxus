// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { useFramework, useServiceOptional } from "@myoxus/infra";
import { Box, Checkbox, Divider, MyoxusText } from "@myoxus/ui-facade";
import { computed, signal } from "@preact/signals-core";
import type { CodeBlockModel, LatexBlockModel } from "@virgultum/core/models";
import type {
  EditorDocumentPickerControls,
  EditorDocumentPickerItem,
  EditorDocumentPickerState,
} from "@virgultum/core/services";
import type { Store } from "@virgultum/core/store";
import { getNumberPrefix } from "@virgultum/core/utils";
import Fuse from "fuse.js";
import {
  type CSSProperties,
  forwardRef,
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
} from "react";

import type { Member } from "../../../modules/permissions/entities/members";
import { MemberSearchService } from "../../../modules/permissions";
import { EditorDocumentPicker } from "../../view-extensions/editor-view/editor-chrome/document-picker";
import { bindFloatingAnchor } from "./page-floating-anchor";
import { PageInteraction, type PickerStart } from "./page-interaction";
import type { LinkAnchor } from "./page-link";
import {
  type PageContent,
  type PageLine,
  readPageContent,
} from "./plain-page-model";

type CommentOrderItem = PageContent["order"][number];

function isCommentLine(item: CommentOrderItem): item is PageLine {
  return (
    item.kind === "text" ||
    item.kind === "quote" ||
    item.kind === "bulleted" ||
    item.kind === "numbered" ||
    item.kind === "todo"
  );
}
import { TextField } from "./plain-page-view";
import "./plain-page.css";

const PageCode = lazy(() => import("./page-code"));
const PageEquation = lazy(() => import("./page-equation"));
const LinkMenu = lazy(() => import("./page-link"));

const BULLET_GLYPHS = ["•", "◦", "▪"] as const;
const MAX_VISIBLE_MEMBERS = 3;
const MEMBER_OVERFLOW_ITEM_ID = "member:overflow";

function headingStyle(
  heading: NonNullable<PageLine["heading"]>,
): CSSProperties {
  const slot = heading === "h6" ? "h5" : heading;
  return {
    fontFamily: `var(--myoxus-typography-${slot}-family)`,
    fontSize: `calc(var(--myoxus-font-h-${heading[1]}) * var(--myoxus-document-reading-scale,1))`,
    fontWeight: `var(--myoxus-typography-${slot}-weight)`,
    fontStyle: `var(--myoxus-typography-${slot}-font-style)`,
    lineHeight: `var(--myoxus-typography-${slot}-line-height)`,
    letterSpacing: `var(--myoxus-typography-${slot}-letter-spacing)`,
    textDecoration: `var(--myoxus-typography-${slot}-decoration)`,
    textTransform:
      `var(--myoxus-typography-${slot}-text-transform)` as CSSProperties["textTransform"],
  };
}

export interface CommentMentionMember {
  readonly id: string;
  readonly name?: string | null;
  readonly email?: string | null;
  readonly avatarUrl?: string | null;
}

export interface CommentPageSurfaceHandle {
  readonly focusLastTextEnd: () => boolean;
  readonly format: (mark: string) => void;
  readonly applyLink: (url: string, replacementText?: string) => boolean;
  readonly openMentionPicker: () => boolean;
  readonly isComposing: () => boolean;
  readonly isMentionPickerOpen: () => boolean;
  readonly selectedText: () => string;
}

export interface CommentPageSurfaceProps {
  readonly doc: Store;
  readonly readonly?: boolean;
  readonly placeholder?: string;
  readonly onOpenInlineLink?: () => void;
  readonly onContentChange?: () => void;
  readonly onMentionOpenChange?: (open: boolean) => void;
  /** Optional deterministic member source used in tests or custom hosts. */
  readonly searchMembers?: (query: string) => readonly CommentMentionMember[];
}

function listNestingDepth(model: PageLine["model"]): number {
  let depth = 0;
  let parent = model.store.getParent(model);
  while (parent?.flavour === "myoxus:list") {
    depth += 1;
    parent = model.store.getParent(parent);
  }
  return depth;
}

function CommentMentionPicker({
  owner,
  start,
  root,
  close,
  searchMembers,
}: {
  readonly owner: PageInteraction;
  readonly start: PickerStart;
  readonly root: HTMLElement;
  readonly close: () => void;
  readonly searchMembers?: (query: string) => readonly CommentMentionMember[];
}) {
  const t = useI18n();
  const memberSearch = useServiceOptional(MemberSearchService);
  const [controls, setControls] = useState<EditorDocumentPickerControls>();
  const tRef = useRef(t);
  tRef.current = t;
  const searchMembersRef = useRef(searchMembers);
  searchMembersRef.current = searchMembers;

  useLayoutEffect(() => {
    const input = root.querySelector<HTMLElement>("[data-page-body]");
    if (!input) {
      close();
      return;
    }

    const stop = new AbortController();
    const membersSignal = signal<readonly CommentMentionMember[]>([]);
    const loadingSignal = signal(false);
    const querySignal = signal("");
    const expandedSignal = signal(false);
    const keys = new Set<(event: KeyboardEvent) => void>();
    let selectedId: string | null = null;
    let releaseAnchor: (() => void) | undefined;
    let lastQuery: string | undefined;

    const getAnchorRect = () => {
      const sel = document.getSelection();
      if (sel && sel.rangeCount > 0) {
        const rect = sel.getRangeAt(0).getBoundingClientRect();
        if (rect.width > 0 || rect.height > 0) return rect;
      }
      return input.getBoundingClientRect();
    };

    const toPickerItem = (
      member: CommentMentionMember,
      highlights?: readonly (readonly [number, number])[],
    ): EditorDocumentPickerItem => ({
      id: `member:${member.id}`,
      name: member.name || member.email || member.id,
      icon: "AccountIcon" as const,
      avatar: member.avatarUrl ?? undefined,
      highlights,
    });

    const snapshot = computed<EditorDocumentPickerState>(() => {
      const members = membersSignal.value;
      const loading = loadingSignal.value;
      const query = querySignal.value;
      const expanded = expandedSignal.value;

      let matchedItems: EditorDocumentPickerItem[];
      if (query.length === 0) {
        matchedItems = members.map((member) => toPickerItem(member));
      } else {
        const searchable = members.map((member) => ({
          member,
          displayName: member.name || member.email || member.id,
        }));
        const fuse = new Fuse(searchable, {
          keys: ["displayName"],
          includeMatches: true,
          includeScore: true,
          ignoreLocation: true,
          threshold: 0.0,
        });
        matchedItems = fuse.search(query).map((hit) => {
          const highlights = hit.matches?.flatMap((match) =>
            match.indices.map(([from, to]) => [from, to + 1] as const),
          );
          return toPickerItem(hit.item.member, highlights);
        });
      }

      const items: EditorDocumentPickerItem[] =
        !expanded && matchedItems.length > MAX_VISIBLE_MEMBERS
          ? [
              ...matchedItems.slice(0, MAX_VISIBLE_MEMBERS),
              {
                id: MEMBER_OVERFLOW_ITEM_ID,
                name: tRef.current[
                  "com.myoxus.editor.at-menu.more-members-hint"
                ]({
                  count: String(matchedItems.length - MAX_VISIBLE_MEMBERS),
                }),
                icon: "MoreHorizontalIcon" as const,
              },
            ]
          : matchedItems;

      return {
        open: true,
        query,
        groups: [
          {
            id: "members",
            name: tRef.current["com.myoxus.editor.at-menu.mention-members"](),
            loading,
            emptyMessage:
              !loading && items.length === 0
                ? tRef.current["com.myoxus.selectPage.empty"]()
                : undefined,
            items,
          },
        ],
        preferredId:
          items.find((item) => item.id === selectedId)?.id ?? items[0]?.id,
      };
    });

    const cancel = () => {
      if (!stop.signal.aborted) {
        stop.abort();
        close();
      }
    };

    const syncFromRange = () => {
      if (stop.signal.aborted || owner.isComposing) return;
      const activeRange = owner.pickerRange(start);
      if (!activeRange || activeRange.query.startsWith(" ")) {
        cancel();
        return;
      }
      if (lastQuery === activeRange.query) return;
      lastQuery = activeRange.query;
      querySignal.value = activeRange.query;
      expandedSignal.value = false;

      if (searchMembersRef.current) {
        loadingSignal.value = false;
        membersSignal.value = searchMembersRef.current(activeRange.query);
      } else if (memberSearch) {
        memberSearch.search(activeRange.query);
      }
    };

    let resultSub: { unsubscribe: () => void } | undefined;
    let loadingSub: { unsubscribe: () => void } | undefined;
    if (!searchMembersRef.current && memberSearch) {
      resultSub = memberSearch.result$.subscribe((list: Member[]) => {
        membersSignal.value = list.map((member) => ({
          id: member.id,
          name: member.name,
          email: member.email,
          avatarUrl: member.avatarUrl,
        }));
      });
      loadingSub = memberSearch.isLoading$.subscribe((loading: boolean) => {
        loadingSignal.value = loading;
      });
    }

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        cancel();
        return;
      }
      for (const listener of keys) {
        listener(event);
      }
    };

    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (
        target instanceof Element &&
        target.closest('[data-myoxus-ui-role="editor-document-picker"]')
      ) {
        return;
      }
      cancel();
    };

    const deferSync = () => queueMicrotask(syncFromRange);
    input.addEventListener("keydown", onKeyDown, {
      capture: true,
      signal: stop.signal,
    });
    input.addEventListener("input", deferSync, { signal: stop.signal });
    document.addEventListener("selectionchange", deferSync, {
      signal: stop.signal,
    });
    document.addEventListener("pointerdown", onPointerDown, {
      capture: true,
      signal: stop.signal,
    });

    const pickerControls: EditorDocumentPickerControls = {
      input,
      getSnapshot: () => snapshot.value,
      subscribe: (listener) => snapshot.subscribe(listener),
      subscribeKeys: (listener) => {
        keys.add(listener);
        return () => {
          keys.delete(listener);
        };
      },
      activate: (id) => {
        selectedId = id;
      },
      choose: (id) => {
        if (id === MEMBER_OVERFLOW_ITEM_ID) {
          expandedSignal.value = true;
          return;
        }
        const memberId = id.replace(/^member:/, "");
        const activeRange = owner.pickerRange(start);
        const query = activeRange?.query ?? querySignal.value;
        const insert = owner.consumePicker(start, query);
        insert?.(memberId, "mention");
        cancel();
      },
      cancel,
      setAnchor: (floating) => {
        releaseAnchor?.();
        releaseAnchor = undefined;
        if (!floating || stop.signal.aborted) return;
        releaseAnchor = bindFloatingAnchor(
          { contextElement: input, getBoundingClientRect: getAnchorRect },
          floating,
          { minWidth: 1 },
        );
      },
    };
    setControls(pickerControls);

    syncFromRange();

    return () => {
      stop.abort();
      resultSub?.unsubscribe();
      loadingSub?.unsubscribe();
      releaseAnchor?.();
      memberSearch?.reset();
    };
  }, [close, memberSearch, owner, root, start]);

  if (!controls) return null;
  return <EditorDocumentPicker controls={controls} />;
}

function CommentBlockNode({
  block,
  readonly,
  composing,
  linkMenu,
}: {
  readonly block: CommentOrderItem;
  readonly readonly: boolean;
  readonly composing: () => boolean;
  readonly linkMenu?: (value: LinkAnchor, open?: number) => void;
}) {
  if (block.kind === "code") {
    return (
      <div
        data-block-id={block.model.id}
        data-page-code=""
        contentEditable={false}
      >
        <Suspense fallback={null}>
          <PageCode
            model={block.model as CodeBlockModel}
            readonly={readonly}
            enableAI={false}
            enableComment={false}
          />
        </Suspense>
      </div>
    );
  }

  if (block.kind === "equation") {
    return (
      <div
        data-block-id={block.model.id}
        data-page-equation=""
        contentEditable={false}
      >
        <Suspense fallback={null}>
          <PageEquation
            model={block.model as LatexBlockModel}
            readonly={readonly}
          />
        </Suspense>
      </div>
    );
  }

  if (block.kind === "divider") {
    return (
      <div
        data-block-id={block.model.id}
        data-page-divider={block.model.id}
        contentEditable={false}
      >
        <Divider space="compact" />
      </div>
    );
  }

  if (!isCommentLine(block)) {
    return null;
  }

  const line = block;
  const field = (
    <TextField
      line={line}
      readonly={readonly}
      composing={composing}
      linkMenu={linkMenu}
    />
  );

  const nestedDepth =
    line.kind === "bulleted" || line.kind === "numbered" || line.kind === "todo"
      ? listNestingDepth(line.model)
      : 0;
  const indentStyle =
    line.depth > 0
      ? { paddingInlineStart: `${line.depth * 1.25}rem` }
      : undefined;

  if (line.kind === "quote") {
    return (
      <blockquote
        data-page-block="quote"
        data-block-id={line.model.id}
        style={{
          margin: 0,
          borderInlineStart: "2px solid var(--myoxus-primary-color)",
          paddingInlineStart: "var(--mantine-spacing-xs)",
          ...indentStyle,
        }}
      >
        {field}
      </blockquote>
    );
  }

  if (line.kind === "bulleted") {
    const bullet = BULLET_GLYPHS[nestedDepth % BULLET_GLYPHS.length];
    return (
      <div
        data-page-block="list"
        data-list-type="bulleted"
        data-block-id={line.model.id}
        style={indentStyle}
      >
        <span data-page-list-marker="" contentEditable={false}>
          {bullet}
        </span>
        {field}
      </div>
    );
  }

  if (line.kind === "numbered") {
    const prefix = getNumberPrefix(line.ordinal, nestedDepth);
    return (
      <div
        data-page-block="list"
        data-list-type="numbered"
        data-block-id={line.model.id}
        style={indentStyle}
      >
        <span data-page-list-marker="" contentEditable={false}>
          {prefix}
        </span>
        {field}
      </div>
    );
  }

  if (line.kind === "todo") {
    return (
      <div
        data-page-block="list"
        data-list-type="todo"
        data-checked={line.checked ? "true" : undefined}
        data-block-id={line.model.id}
        style={indentStyle}
      >
        <span data-page-list-marker="" contentEditable={false}>
          <Checkbox
            checked={line.checked}
            disabled={readonly}
            onChange={(checked) => {
              if (readonly || line.model.store.readonly) return;
              line.model.store.updateBlock(line.model, { checked });
            }}
          />
        </span>
        {field}
      </div>
    );
  }

  return (
    <p
      data-page-block="paragraph"
      data-block-id={line.model.id}
      role={line.heading ? "heading" : undefined}
      aria-level={line.heading ? Number(line.heading[1]) : undefined}
      data-heading={line.heading}
      style={{
        ...(line.heading ? headingStyle(line.heading) : {}),
        ...indentStyle,
      }}
    >
      {field}
    </p>
  );
}

/**
 * Constrained AGPL `PlainPageView` profile tailored for comments and replies.
 * Operates directly over a Virgultum `Store` without Lit `<editor-host>`,
 * supporting paragraphs, lists, quotes, code blocks, equations, dividers,
 * inline formatting/links, and `@`-only workspace member mentions.
 */
export const CommentPageSurface = forwardRef<
  CommentPageSurfaceHandle,
  CommentPageSurfaceProps
>(function CommentPageSurface(
  {
    doc,
    readonly = false,
    placeholder,
    onOpenInlineLink,
    onContentChange,
    onMentionOpenChange,
    searchMembers,
  },
  ref,
) {
  const t = useI18n();
  const framework = useFramework();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const controllerRef = useRef<PageInteraction | null>(null);
  const linesRef = useRef<PageLine[]>([]);
  const writableRef = useRef(!readonly);
  writableRef.current = !readonly;

  const [version, bump] = useReducer((n: number) => n + 1, 0);
  const [mentionStart, setMentionStart] = useState<PickerStart | null>(null);
  const [activeLink, setActiveLink] = useState<{
    readonly anchor: LinkAnchor;
    readonly open?: number;
  } | null>(null);
  const mentionOpenRef = useRef(false);
  mentionOpenRef.current = mentionStart !== null;

  const callbacksRef = useRef({
    onOpenInlineLink,
    onContentChange,
    onMentionOpenChange,
  });
  callbacksRef.current = {
    onOpenInlineLink,
    onContentChange,
    onMentionOpenChange,
  };

  useEffect(() => {
    callbacksRef.current.onMentionOpenChange?.(mentionStart !== null);
  }, [mentionStart]);

  const refresh = useCallback(() => {
    bump();
    callbacksRef.current.onContentChange?.();
  }, []);

  useEffect(() => {
    const spaceDoc = doc.spaceDoc;
    spaceDoc?.on?.("afterTransaction", refresh);
    const rootSub = doc.slots?.rootAdded?.subscribe?.(refresh);
    const blockSub = doc.slots?.blockUpdated?.subscribe?.(refresh);
    return () => {
      spaceDoc?.off?.("afterTransaction", refresh);
      rootSub?.unsubscribe?.();
      blockSub?.unsubscribe?.();
    };
  }, [doc, refresh]);

  const content = useMemo(() => {
    void version;
    try {
      return readPageContent(doc);
    } catch {
      return null;
    }
  }, [doc, version]);

  const blocks = useMemo(() => {
    if (!content) return [] as CommentOrderItem[];
    return content.order.filter(
      (block) =>
        isCommentLine(block) ||
        block.kind === "code" ||
        block.kind === "equation" ||
        block.kind === "divider",
    );
  }, [content]);

  linesRef.current = useMemo(() => blocks.filter(isCommentLine), [blocks]);

  const isEmpty = useMemo(() => {
    if (blocks.length === 0) return true;
    return blocks.every(
      (block) => isCommentLine(block) && block.text.length === 0,
    );
  }, [blocks]);

  useLayoutEffect(() => {
    if (readonly || !rootRef.current || !doc.spaceDoc) {
      controllerRef.current?.dispose();
      controllerRef.current = null;
      return;
    }

    const interaction = new PageInteraction(
      doc,
      rootRef.current,
      () => linesRef.current,
      () => writableRef.current,
      refresh,
      (start) => {
        if (start.trigger === "@") {
          setMentionStart(start);
        }
      },
      framework,
      undefined,
      {
        pasteMode: "plain",
        modEnterBreaksParagraph: true,
        openInlineLink: () => callbacksRef.current.onOpenInlineLink?.(),
      },
    );
    controllerRef.current = interaction;

    return () => {
      interaction.dispose();
      if (controllerRef.current === interaction) {
        controllerRef.current = null;
      }
    };
  }, [doc, framework, readonly, refresh]);

  useLayoutEffect(() => {
    controllerRef.current?.afterRender();
  });

  useImperativeHandle(
    ref,
    () => ({
      focusLastTextEnd: () =>
        controllerRef.current?.focusLastTextEnd() ?? false,
      format: (mark: string) => {
        controllerRef.current?.format(mark);
      },
      applyLink: (url: string, replacementText?: string) =>
        controllerRef.current?.applyLink(url, replacementText) ?? false,
      openMentionPicker: () =>
        controllerRef.current?.openMentionPicker() ?? false,
      isComposing: () => controllerRef.current?.isComposing ?? false,
      isMentionPickerOpen: () => mentionOpenRef.current,
      selectedText: () => controllerRef.current?.selectedText() ?? "",
    }),
    [],
  );

  const isComposing = useCallback(
    () => controllerRef.current?.isComposing ?? false,
    [],
  );

  const handleLinkMenu = useCallback((anchor: LinkAnchor, open?: number) => {
    setActiveLink({ anchor, open });
  }, []);

  const closeMention = useCallback(() => {
    setMentionStart(null);
  }, []);

  const resolvedPlaceholder =
    placeholder ?? t["com.myoxus.notification.comment-prompt"]();

  return (
    <Box
      ref={rootRef}
      pos="relative"
      data-page-renderer="comment"
      data-comment-empty={isEmpty ? "true" : undefined}
      data-readonly={readonly ? "true" : "false"}
    >
      {!readonly && isEmpty && resolvedPlaceholder ? (
        <Box
          pos="absolute"
          top={0}
          left={0}
          right={0}
          style={{ pointerEvents: "none", userSelect: "none" }}
          aria-hidden="true"
        >
          <MyoxusText tone="tertiary" typographySlot="body-small">
            {resolvedPlaceholder}
          </MyoxusText>
        </Box>
      ) : null}

      <div
        data-page-body=""
        contentEditable={readonly ? undefined : true}
        suppressContentEditableWarning
        style={{ outline: "none", minHeight: readonly ? undefined : "2.5rem" }}
      >
        {blocks.map((block) => (
          <CommentBlockNode
            key={block.model.id}
            block={block}
            readonly={readonly}
            composing={isComposing}
            linkMenu={handleLinkMenu}
          />
        ))}
      </div>

      {!readonly && mentionStart && controllerRef.current && rootRef.current ? (
        <CommentMentionPicker
          owner={controllerRef.current}
          start={mentionStart}
          root={rootRef.current}
          close={closeMention}
          searchMembers={searchMembers}
        />
      ) : null}

      {activeLink ? (
        <Suspense fallback={null}>
          <LinkMenu
            anchor={activeLink.anchor}
            readonly={readonly}
            dismiss={() => setActiveLink(null)}
          />
        </Suspense>
      ) : null}
    </Box>
  );
});
