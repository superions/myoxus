// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { LiveData } from "@myoxus/infra";
import { batch, computed, signal } from "@preact/signals-core";
import {
  BODY_STORY_ID,
  extractParagraphText,
  getStoryBlocksMap,
  listOrderedStoryBlocks,
  type TextDocParaProps,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import {
  getTextDocStyleSheet,
  resolveEffectiveParaProps,
  resolveStyleChain,
  type TextDocStyleSheet,
} from "@virgultum/content/text-doc/styles-ops";
import type {
  EditorOutlineControls,
  EditorOutlineEntry,
  EditorOutlineState,
} from "@virgultum/core/services";
import { OUTLINE_SETTINGS_KEY } from "@virgultum/core/utils";
import type * as Y from "yjs";

const HEADING_ICONS = [
  "Heading1Icon",
  "Heading2Icon",
  "Heading3Icon",
  "Heading4Icon",
  "Heading5Icon",
  "Heading6Icon",
] as const satisfies ReadonlyArray<EditorOutlineEntry["icon"]>;

const HEADING_STYLE_PATTERN = /^Heading\s*([1-9])$/i;

export interface TextDocStaticOutlineItem {
  readonly id?: string;
  /** Heading title as returned by server `TextDocOutlineTarget.title`. */
  readonly title?: string;
  /** Legacy/fallback alias for `title`. */
  readonly text?: string;
  /** 1-based heading level (1..9) as returned by server preview outline metadata. */
  readonly level: number;
  readonly pageIndex?: number;
  readonly pageNumber?: number;
  readonly blockId?: string;
}

export interface TextDocOutlineTarget {
  readonly id: string;
  readonly label: string;
  /** 0-based outline level (0..8). */
  readonly level: number;
  readonly blockId?: string;
  readonly pageIndex?: number;
}

export interface TextDocOutlineControllerOptions {
  /** Live collaborative session (Edit Canvas / `WD-06b` + `WD-12`). */
  readonly session?: TextDocSession | null;
  /** Optional direct `Y.Doc` when reading outline outside a `TextDocSession`. */
  readonly ydoc?: Y.Doc | null;
  /** Optional server-derived Print Preview outline entries (used when no live Yjs session is mounted or while Print Preview is active). */
  readonly staticEntries?: readonly TextDocStaticOutlineItem[];
  readonly preferStaticEntries?: boolean;
  /** Optional DOM root container for Edit Canvas scroll-to-block & scrollspy. */
  readonly container$?: LiveData<HTMLElement | null>;
  readonly labels: EditorOutlineState["labels"];
  readonly readonly?: boolean;
  readonly compactWindowRadius?: number;
  readonly hideHeader?: boolean;
  readonly onNavigate?: (target: TextDocOutlineTarget) => void;
}

function headingIconForOutlineLevel(
  zeroBasedLevel: number,
): EditorOutlineEntry["icon"] {
  const clamped = Math.max(
    0,
    Math.min(HEADING_ICONS.length - 1, Math.floor(zeroBasedLevel)),
  );
  return HEADING_ICONS[clamped];
}

function resolveHeadingLevelFromPara(
  sheet: TextDocStyleSheet,
  props: TextDocParaProps | undefined,
): number | null {
  const effective = resolveEffectiveParaProps(sheet, props).props;
  const rawOutline =
    effective.outlineLevel ?? (effective as Record<string, unknown>).outlineLvl;
  if (typeof rawOutline === "number" && Number.isFinite(rawOutline)) {
    // ECMA-376 §17.3.1.20: outlineLevel 9 explicitly marks body text and must
    // NOT fall through to style-name heuristics.
    return rawOutline >= 0 && rawOutline <= 8 ? Math.floor(rawOutline) : null;
  }
  const styleId = effective.style ?? props?.style;
  if (typeof styleId === "string" && styleId.trim().length > 0) {
    const trimmed = styleId.trim();
    const directMatch = HEADING_STYLE_PATTERN.exec(trimmed);
    if (directMatch) {
      return Number(directMatch[1]) - 1;
    }
    const chain = resolveStyleChain(sheet, trimmed);
    for (let i = chain.length - 1; i >= 0; i--) {
      const s = chain[i];
      const idMatch = HEADING_STYLE_PATTERN.exec(s.id.trim());
      if (idMatch) return Number(idMatch[1]) - 1;
      const nameMatch = HEADING_STYLE_PATTERN.exec(s.name.trim());
      if (nameMatch) return Number(nameMatch[1]) - 1;
    }
  }
  return null;
}

function mapStaticOutlineEntries(
  staticEntries: readonly TextDocStaticOutlineItem[] | undefined,
): TextDocOutlineTarget[] {
  if (!staticEntries?.length) return [];
  const out: TextDocOutlineTarget[] = [];
  for (let idx = 0; idx < staticEntries.length; idx++) {
    const item = staticEntries[idx];
    const label = (item.title ?? item.text ?? "").trim();
    if (!label) continue;
    const rawLevel = Number.isFinite(item.level) ? item.level : 1;
    const level = Math.max(0, Math.min(8, Math.floor(rawLevel) - 1));
    out.push({
      id:
        item.id ?? item.blockId ?? `word-outline:${idx}:${item.pageIndex ?? 0}`,
      label,
      level,
      blockId: item.blockId,
      pageIndex: item.pageIndex,
    });
  }
  return out;
}

function outlineTargetsEqual(
  a: readonly TextDocOutlineTarget[],
  b: readonly TextDocOutlineTarget[],
): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i];
    const y = b[i];
    if (
      x.id !== y.id ||
      x.label !== y.label ||
      x.level !== y.level ||
      x.blockId !== y.blockId ||
      x.pageIndex !== y.pageIndex
    ) {
      return false;
    }
  }
  return true;
}

/**
 * Extract ordered heading outline entries (`Heading 1–9` / `outlineLevel 0..8`)
 * directly from the `myoxus:text-doc` `body` story.
 */
export function extractTextDocOutlineTargets(
  ydoc: Y.Doc,
): TextDocOutlineTarget[] {
  const sheet = getTextDocStyleSheet(ydoc);
  const blocks = listOrderedStoryBlocks(ydoc, BODY_STORY_ID);
  const out: TextDocOutlineTarget[] = [];

  for (const block of blocks) {
    if (block.kind !== "para") continue;
    const level = resolveHeadingLevelFromPara(sheet, block.props);
    if (level === null) continue;
    const text = extractParagraphText(
      ydoc,
      BODY_STORY_ID,
      block.blockId,
      "final",
    )
      .replace(/\s+/gu, " ")
      .trim();
    if (!text) continue;
    out.push({
      id: block.blockId,
      label: text,
      level,
      blockId: block.blockId,
    });
  }

  return out;
}

function escapeSelectorValue(value: string): string {
  return typeof CSS !== "undefined" && typeof CSS.escape === "function"
    ? CSS.escape(value)
    : value.replace(/["\\]/g, "\\$&");
}

function findWordBlockElement(
  container: HTMLElement | null,
  blockId: string,
): HTMLElement | null {
  const scope: ParentNode | null =
    container ?? (typeof document !== "undefined" ? document : null);
  if (!scope) return null;
  const escaped = escapeSelectorValue(blockId);
  return (
    scope.querySelector<HTMLElement>(
      `[data-word-block-id="${escaped}"], [data-block-id="${escaped}"], [data-word-run-block-id="${escaped}"]`,
    ) ?? null
  );
}

function scrollToWordBlockWithHighlight(
  container: HTMLElement | null,
  blockId: string,
): () => void {
  const target = findWordBlockElement(container, blockId);
  if (!target) return () => {};

  target.scrollIntoView({ behavior: "smooth", block: "center" });

  const prevBg = target.style.backgroundColor;
  const prevRadius = target.style.borderRadius;
  const prevTransition = target.style.transition;

  target.style.transition = "background-color 180ms ease";
  target.style.backgroundColor = "var(--myoxus-hover-color)";
  target.style.borderRadius = "var(--mantine-radius-sm)";

  let cleared = false;
  const clear = () => {
    if (cleared) return;
    cleared = true;
    clearTimeout(timer);
    target.style.backgroundColor = prevBg;
    target.style.borderRadius = prevRadius;
    target.style.transition = prevTransition;
  };
  const timer = setTimeout(clear, 1000);
  return clear;
}

/**
 * Workspace-scope `EditorOutlineControls` adapter powering the shared
 * `EditorDocumentOutline` sidecard for `TextDocument`s in both Print Preview
 * (`staticEntries`) and live collaborative Edit Canvas (`session`/`ydoc`) modes.
 */
export function createTextDocOutlineController(
  options: TextDocOutlineControllerOptions,
): EditorOutlineControls {
  const {
    session = null,
    ydoc: explicitYDoc = null,
    staticEntries,
    preferStaticEntries = false,
    container$,
    labels,
    readonly: explicitReadonly,
    compactWindowRadius = 0,
    hideHeader = true,
    onNavigate,
  } = options;

  const ydoc = session?.ydoc ?? explicitYDoc;
  const active = signal<string | null>(null);
  const center = signal<number | null>(null);
  const icons = signal(false);
  const readonlySignal = signal<boolean>(
    explicitReadonly ?? session?.readonly ?? true,
  );

  try {
    const stored =
      typeof localStorage !== "undefined"
        ? localStorage.getItem(OUTLINE_SETTINGS_KEY)
        : null;
    if (stored) {
      const parsed = JSON.parse(stored) as { showIcons?: unknown };
      icons.value = parsed.showIcons === true;
    }
  } catch {
    /* Ignore malformed personal outline settings. */
  }

  let subscribers = 0;
  let cleanups: Array<() => void> = [];
  let clearHighlight = () => {};
  let lockTimer: ReturnType<typeof setTimeout> | null = null;
  let locked = false;

  const readTargets = (): TextDocOutlineTarget[] => {
    if (preferStaticEntries) {
      return mapStaticOutlineEntries(staticEntries);
    }
    // Once a live `myoxus:text-doc` body story is initialized, its extracted
    // headings are authoritative even when empty (never resurrecting stale
    // Print Preview static entries after the last heading is deleted).
    if (ydoc && getStoryBlocksMap(ydoc, BODY_STORY_ID)) {
      return extractTextDocOutlineTargets(ydoc);
    }
    return mapStaticOutlineEntries(staticEntries);
  };

  const targetsSignal = signal<TextDocOutlineTarget[]>(readTargets());

  const project = (): EditorOutlineState => {
    const targets = targetsSignal.value;
    const compact = compactWindowRadius > 0;
    const activeIndex = Math.max(
      0,
      targets.findIndex((item) => item.id === active.value),
    );
    const windowCenter = Math.min(
      Math.max(center.value ?? activeIndex, 0),
      Math.max(0, targets.length - 1),
    );
    const start = compact ? Math.max(0, windowCenter - compactWindowRadius) : 0;
    const end = compact
      ? Math.min(targets.length, windowCenter + compactWindowRadius + 1)
      : targets.length;

    const entries: EditorOutlineEntry[] = targets
      .slice(start, end)
      .map((target) => ({
        id: target.id,
        label: target.label,
        level: target.level,
        icon: headingIconForOutlineLevel(target.level),
      }));

    return {
      labels,
      hideHeader,
      activeId: active.value,
      showIcons: icons.value,
      sorting: false,
      edgeless: false,
      readonly: readonlySignal.value,
      notice: false,
      entries,
      notes: [],
      previous: compact && start > 0 ? windowCenter - 1 : undefined,
      next: compact && end < targets.length ? windowCenter + 1 : undefined,
      drop: undefined,
    };
  };

  const snapshot = computed(() => project());

  const updateActiveFromScroll = (
    targets: readonly TextDocOutlineTarget[] = targetsSignal.value,
  ) => {
    if (locked || typeof window === "undefined") return;
    const container = container$?.value ?? null;
    if (!container) return;
    if (targets.length === 0) return;

    const rect = container.getBoundingClientRect();
    const viewportTop = Math.max(0, Math.min(rect.top, window.innerHeight));
    const viewportHeight = Math.min(rect.height, window.innerHeight);
    const centerY = viewportTop + viewportHeight / 2;

    let foundAnyElement = false;
    let firstFoundId: string | null = null;
    let nextId: string | null = null;
    for (const target of targets) {
      if (!target.blockId) continue;
      const el = findWordBlockElement(container, target.blockId);
      if (!el) continue;
      if (!foundAnyElement) {
        foundAnyElement = true;
        firstFoundId = target.id;
      }
      const elRect = el.getBoundingClientRect();
      if (elRect.top + elRect.height / 2 < centerY + elRect.height) {
        nextId = target.id;
      }
    }
    if (!foundAnyElement) return;
    const resolvedId = nextId ?? firstFoundId;
    if (active.value !== resolvedId) {
      batch(() => {
        center.value = null;
        active.value = resolvedId;
      });
    }
  };

  const refreshTargetsAndScroll = () => {
    const nextTargets = readTargets();
    const changed = !outlineTargetsEqual(targetsSignal.value, nextTargets);
    batch(() => {
      if (changed) {
        targetsSignal.value = nextTargets;
        if (
          active.value !== null &&
          !nextTargets.some((t) => t.id === active.value)
        ) {
          active.value = null;
          center.value = null;
        }
      }
      updateActiveFromScroll(changed ? nextTargets : targetsSignal.value);
    });
  };

  const attach = () => {
    const localCleanups: Array<() => void> = [];
    // Sync initial targets on re-attach in case edits occurred while detached.
    refreshTargetsAndScroll();

    if (ydoc) {
      let pendingRaf: number | null = null;
      let pendingTimer: ReturnType<typeof setTimeout> | null = null;
      const cancelPending = () => {
        if (pendingRaf !== null && typeof window !== "undefined") {
          window.cancelAnimationFrame(pendingRaf);
          pendingRaf = null;
        }
        if (pendingTimer !== null) {
          clearTimeout(pendingTimer);
          pendingTimer = null;
        }
      };
      const onTxn = (txn: Y.Transaction) => {
        if (txn.changed.size === 0) return;
        if (pendingRaf !== null || pendingTimer !== null) return;
        if (
          typeof window !== "undefined" &&
          typeof window.requestAnimationFrame === "function"
        ) {
          pendingRaf = window.requestAnimationFrame(() => {
            pendingRaf = null;
            refreshTargetsAndScroll();
          });
        } else {
          pendingTimer = setTimeout(() => {
            pendingTimer = null;
            refreshTargetsAndScroll();
          }, 16);
        }
      };
      ydoc.on("afterTransaction", onTxn);
      localCleanups.push(() => {
        ydoc.off("afterTransaction", onTxn);
        cancelPending();
      });
    }

    if (session && explicitReadonly === undefined) {
      readonlySignal.value = session.readonly;
      const unsubSession = session.subscribe(() => {
        const next = session.readonly;
        if (readonlySignal.value !== next) {
          readonlySignal.value = next;
        }
      });
      localCleanups.push(unsubSession);
    }

    if (container$) {
      const sub = container$.subscribe(() => updateActiveFromScroll());
      localCleanups.push(() => sub.unsubscribe());
    }
    if (typeof window !== "undefined" && container$) {
      let scrollRaf: number | null = null;
      const onScroll = (event: Event) => {
        const container = container$.value;
        if (!container) return;
        const src = event.target;
        if (
          src instanceof Node &&
          src !== document &&
          !container.contains(src) &&
          !src.contains(container)
        ) {
          return;
        }
        if (scrollRaf !== null) return;
        scrollRaf = window.requestAnimationFrame(() => {
          scrollRaf = null;
          updateActiveFromScroll();
        });
      };
      window.addEventListener("scroll", onScroll, true);
      localCleanups.push(() => {
        if (scrollRaf !== null) {
          window.cancelAnimationFrame(scrollRaf);
          scrollRaf = null;
        }
        window.removeEventListener("scroll", onScroll, true);
      });
    }
    cleanups = localCleanups;
  };

  return {
    getSnapshot: () => snapshot.value,
    subscribe: (listener) => {
      if (subscribers++ === 0) attach();
      const stop = snapshot.subscribe(listener);
      let unsubscribed = false;
      return () => {
        if (unsubscribed) return;
        unsubscribed = true;
        stop();
        if (--subscribers === 0) {
          cleanups.splice(0).forEach((fn) => fn());
          clearHighlight();
          clearHighlight = () => {};
          if (lockTimer) {
            clearTimeout(lockTimer);
            lockTimer = null;
          }
          locked = false;
        }
      };
    },
    navigate: (id) => {
      const target = targetsSignal.value.find((item) => item.id === id);
      if (!target) return;
      locked = true;
      if (lockTimer) clearTimeout(lockTimer);
      batch(() => {
        active.value = target.id;
        center.value = null;
      });
      if (onNavigate) {
        onNavigate(target);
      } else if (target.blockId) {
        clearHighlight();
        clearHighlight = scrollToWordBlockWithHighlight(
          container$?.value ?? null,
          target.blockId,
        );
      }
      lockTimer = setTimeout(() => {
        locked = false;
        lockTimer = null;
      }, 600);
    },
    window: (index) => {
      center.value = index;
    },
    toggleIcons: () => {
      icons.value = !icons.value;
      try {
        if (typeof localStorage !== "undefined") {
          const prev = JSON.parse(
            localStorage.getItem(OUTLINE_SETTINGS_KEY) || "{}",
          ) as Record<string, unknown>;
          localStorage.setItem(
            OUTLINE_SETTINGS_KEY,
            JSON.stringify({ ...prev, showIcons: icons.value }),
          );
        }
      } catch {
        /* Ignore storage errors. */
      }
    },
    toggleSorting: () => {},
    dismissNotice: () => {},
    select: () => {},
    fit: () => {},
    changeMode: () => {},
    history: (redo) => {
      if (!session || (explicitReadonly ?? session.readonly)) return;
      if (redo) session.redo();
      else session.undo();
    },
    bindNote: () => () => {},
    bindScroll: () => {},
  };
}
