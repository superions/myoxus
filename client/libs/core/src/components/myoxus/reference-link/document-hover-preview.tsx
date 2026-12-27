// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { DocSummaryService } from "@myoxus/core/modules/doc-summary";
import {
  EditorSettingService,
  type HoverPreviewMode,
} from "@myoxus/core/modules/editor-setting";
import { parseDocSearchParams } from "@myoxus/core/modules/navigation/utils";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import {
  type Tag,
  TagService,
  workspaceTagColorRoleOrGrey,
} from "@myoxus/core/modules/tag";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { i18nTime, useI18n } from "@myoxus/i18n";
import {
  EyePanelIcon,
  FolderIcon,
  OpenInNewIcon,
  SplitViewIcon,
} from "@myoxus/icons/react";
import { LiveData, useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  BadgeList,
  BadgeListItem,
  Box,
  Divider,
  Group,
  type HoverCardProps,
  IconButton,
  IconButtonGroup,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
} from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import {
  cloneElement,
  type ComponentType,
  type MouseEvent as ReactMouseEvent,
  type ReactElement,
  type Ref,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { ServerPagePreview } from "../../page-list/server-page-preview";

const MAX_PREVIEW_TAGS = 3;

let modKeyPressed = false;
const modKeyListeners = new Set<() => void>();
let modKeyRefCount = 0;

function notifyModKey(next: boolean) {
  if (modKeyPressed === next) return;
  modKeyPressed = next;
  for (const listener of modKeyListeners) listener();
}

function handleModKeyEvent(event: KeyboardEvent) {
  notifyModKey(event.metaKey || event.ctrlKey);
}

function handleModKeyBlur() {
  notifyModKey(false);
}

function useModKeyPressed(active: boolean): boolean {
  const [pressed, setPressed] = useState(modKeyPressed);

  useEffect(() => {
    if (!active || typeof window === "undefined") {
      setPressed(false);
      return;
    }
    const listener = () => setPressed(modKeyPressed);
    modKeyListeners.add(listener);
    if (modKeyRefCount === 0) {
      window.addEventListener("keydown", handleModKeyEvent);
      window.addEventListener("keyup", handleModKeyEvent);
      window.addEventListener("blur", handleModKeyBlur);
    }
    modKeyRefCount += 1;
    setPressed(modKeyPressed);
    return () => {
      modKeyListeners.delete(listener);
      modKeyRefCount = Math.max(0, modKeyRefCount - 1);
      if (modKeyRefCount === 0) {
        window.removeEventListener("keydown", handleModKeyEvent);
        window.removeEventListener("keyup", handleModKeyEvent);
        window.removeEventListener("blur", handleModKeyBlur);
        modKeyPressed = false;
      }
    };
  }, [active]);

  return pressed;
}

function PreviewTagChip({ tag }: { tag: Tag }) {
  const name = useLiveData(tag.value$);
  const color = useLiveData(tag.color$);
  if (!name) return null;
  return (
    <BadgeListItem>
      <Badge tagColorRole={workspaceTagColorRoleOrGrey(color)} truncate>
        {name}
      </Badge>
    </BadgeListItem>
  );
}

function LocalSummaryExcerpt({ pageId }: { pageId: string }) {
  const summaries = useServiceOptional(DocSummaryService);
  const summary$ = useMemo(
    () =>
      summaries ? LiveData.from(summaries.watchDocSummary(pageId), null) : null,
    [pageId, summaries],
  );
  const summary = useLiveData(summary$);
  const trimmed = summary?.trim();
  if (!trimmed) return null;
  return (
    <MyoxusText tone="secondary" typographySlot="body-small" lineClamp={4}>
      {trimmed}
    </MyoxusText>
  );
}

export interface DocumentHoverPreviewProps {
  pageId: string;
  params?: URLSearchParams;
  title?: string;
  Icon?: ComponentType;
  state?: "checking" | "ready" | "unavailable";
  disabled?: boolean;
  openDelay?: number;
  closeDelay?: number;
  position?: HoverCardProps["position"];
  /** Override mode in tests or specialized contexts. */
  modeOverride?: HoverPreviewMode;
  /** Reading view uses right-click contextmenu popovers instead of hover cards. */
  trigger?: "hover" | "contextmenu";
  children: ReactElement;
}

function DocumentHoverPreviewBody({
  pageId,
  params,
  title,
  Icon: UserIcon,
  state,
  onAction,
}: Pick<
  DocumentHoverPreviewProps,
  "pageId" | "params" | "title" | "Icon" | "state"
> & {
  onAction?: () => void;
}) {
  const t = useI18n();
  const displayMeta = useServiceOptional(DocDisplayMetaService);
  const docsService = useServiceOptional(DocsService);
  const organizeService = useServiceOptional(OrganizeService);
  const tagService = useServiceOptional(TagService);
  const peekView = useServiceOptional(PeekViewService)?.peekView;
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const serverService = useServiceOptional(WorkspaceServerService);

  const parsedParams = useMemo(
    () => parseDocSearchParams(params?.toString() ?? ""),
    [params],
  );
  const referenceMode: DocMode | undefined =
    parsedParams.mode === "page" || parsedParams.mode === "edgeless"
      ? parsedParams.mode
      : undefined;
  const referenceToNode = Boolean(
    parsedParams.blockIds?.length || parsedParams.elementIds?.length,
  );

  const resolvedTitle = useLiveData(
    useMemo(
      () =>
        state === "ready" && displayMeta
          ? displayMeta.title$(pageId, { title, reference: true })
          : new LiveData(undefined),
      [displayMeta, pageId, state, title],
    ),
  );
  const ResolvedIcon = useLiveData(
    useMemo(
      () =>
        LiveData.computed((get) => {
          if (state !== "ready") return () => null;
          if (UserIcon) return UserIcon;
          if (!displayMeta) return () => null;
          return get(
            displayMeta.icon$(pageId, {
              mode: referenceMode,
              reference: true,
              referenceToNode,
              title,
            }),
          );
        }),
      [
        displayMeta,
        pageId,
        referenceMode,
        referenceToNode,
        state,
        title,
        UserIcon,
      ],
    ),
  );

  const folderPath =
    useLiveData(
      useMemo(
        () =>
          state === "ready" && organizeService
            ? organizeService.folderTree.folderPathNamesForLinkedDoc$(pageId)
            : null,
        [organizeService, pageId, state],
      ),
    ) ?? [];

  const tags =
    useLiveData(
      useMemo(
        () =>
          state === "ready" && tagService
            ? tagService.tagList.tagsByPageId$(pageId)
            : null,
        [pageId, state, tagService],
      ),
    ) ?? [];

  const docRecord = useLiveData(
    useMemo(
      () =>
        state === "ready" && docsService ? docsService.list.doc$(pageId) : null,
      [docsService, pageId, state],
    ),
  );
  const updatedAt = useLiveData(docRecord?.updatedAt$ ?? null);

  const docRef = useMemo(
    () => ({
      docId: pageId,
      mode: referenceMode,
      blockIds: parsedParams.blockIds,
      elementIds: parsedParams.elementIds,
    }),
    [pageId, parsedParams.blockIds, parsedParams.elementIds, referenceMode],
  );

  const handleOpenPeek = useCallback(
    (event: React.MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (!peekView) return;
      onAction?.();
      void peekView
        .open({
          type: "doc",
          docRef,
          mode: referenceMode,
          blockIds: parsedParams.blockIds,
          elementIds: parsedParams.elementIds,
        })
        .catch(console.error);
    },
    [
      docRef,
      onAction,
      parsedParams.blockIds,
      parsedParams.elementIds,
      peekView,
      referenceMode,
    ],
  );

  const handleOpenSplit = useCallback(
    (event: React.MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      onAction?.();
      workbench?.openDoc(docRef, { at: "beside" });
    },
    [docRef, onAction, workbench],
  );

  const handleOpenActive = useCallback(
    (event: React.MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      onAction?.();
      workbench?.openDoc(docRef);
    },
    [docRef, onAction, workbench],
  );

  const visibleTitle =
    state === "ready"
      ? resolvedTitle || title || t["Untitled"]()
      : (title ??
        (state === "checking"
          ? t.Loading()
          : t["com.myoxus.reference.target-unavailable"]()));

  const visibleTags = tags.slice(0, MAX_PREVIEW_TAGS);
  const overflowTagCount = Math.max(0, tags.length - MAX_PREVIEW_TAGS);
  const canRenderServerPreview =
    state === "ready" &&
    Boolean(workspace && workspace.flavour !== "local" && serverService);

  return (
    <Box data-testid="document-hover-preview-body">
      <Group wrap="nowrap" align="flex-start" mb="xs">
        <Box mt="2xs">
          <ResolvedIcon />
        </Box>
        <Box miw={0} flex={1}>
          <MyoxusText typographySlot="card-title" truncate>
            {visibleTitle}
          </MyoxusText>
          {folderPath.length > 0 ? (
            <Group wrap="nowrap" mt="2xs">
              <FolderIcon />
              <MyoxusText tone="secondary" typographySlot="caption" truncate>
                {folderPath.join(" / ")}
              </MyoxusText>
            </Group>
          ) : null}
        </Box>
      </Group>

      {state === "unavailable" ? (
        <MyoxusText tone="secondary" typographySlot="body-small">
          {t["com.myoxus.reference.target-unavailable"]()}
        </MyoxusText>
      ) : state === "checking" ? (
        <MyoxusText tone="secondary" typographySlot="body-small">
          {t.Loading()}
        </MyoxusText>
      ) : (
        <>
          {visibleTags.length > 0 ? (
            <Box mb="xs">
              <BadgeList>
                {visibleTags.map((tag) => (
                  <PreviewTagChip key={tag.id} tag={tag} />
                ))}
                {overflowTagCount > 0 ? (
                  <BadgeListItem>
                    <Badge tone="neutral">{`+${overflowTagCount}`}</Badge>
                  </BadgeListItem>
                ) : null}
              </BadgeList>
            </Box>
          ) : null}

          <Box mb="xs" data-testid="document-hover-preview-excerpt">
            {canRenderServerPreview ? (
              <ServerPagePreview pageId={pageId} />
            ) : (
              <LocalSummaryExcerpt pageId={pageId} />
            )}
          </Box>

          {peekView || workbench ? (
            <>
              <Divider space="xs" />
              <Group justify="space-between" wrap="nowrap">
                <MyoxusText tone="secondary" typographySlot="caption" truncate>
                  {updatedAt ? i18nTime(updatedAt, { relative: true }) : ""}
                </MyoxusText>
                <IconButtonGroup>
                  {peekView ? (
                    <IconButton
                      size="sm"
                      aria-label={t[
                        "com.myoxus.peek-view-controls.open-doc-in-center-peek"
                      ]()}
                      tooltip={t[
                        "com.myoxus.peek-view-controls.open-doc-in-center-peek"
                      ]()}
                      icon={<EyePanelIcon />}
                      onClick={handleOpenPeek}
                      data-testid="hover-preview-open-peek"
                    />
                  ) : null}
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
                      onClick={handleOpenSplit}
                      data-testid="hover-preview-open-split"
                    />
                  ) : null}
                  {workbench ? (
                    <IconButton
                      size="sm"
                      aria-label={t["com.myoxus.peek-view-controls.open-doc"]()}
                      tooltip={t["com.myoxus.peek-view-controls.open-doc"]()}
                      icon={<OpenInNewIcon />}
                      onClick={handleOpenActive}
                      data-testid="hover-preview-open-doc"
                    />
                  ) : null}
                </IconButtonGroup>
              </Group>
            </>
          ) : null}
        </>
      )}
    </Box>
  );
}

/**
 * Reusable instant document hover preview card for inline links, backlinks,
 * sidebar rows, and graph nodes. Lazily mounts preview content only while open
 * and respects the user's `hoverPreviewMode` preference (`always` | `mod-key` | `off`).
 */
export function DocumentHoverPreview({
  pageId,
  params,
  title,
  Icon,
  state = "ready",
  disabled = false,
  openDelay = 300,
  closeDelay = 150,
  position = "top-start",
  modeOverride,
  trigger = "hover",
  children,
}: DocumentHoverPreviewProps) {
  const editorSettingService = useServiceOptional(EditorSettingService);
  const configuredMode = useLiveData(
    useMemo(
      () =>
        editorSettingService
          ? editorSettingService.editorSetting.hoverPreviewMode.$
          : new LiveData<HoverPreviewMode>("always"),
      [editorSettingService],
    ),
  );
  const mode = modeOverride ?? configuredMode ?? "always";
  const isContextMenu = trigger === "contextmenu";
  const modHeld = useModKeyPressed(
    !isContextMenu && !disabled && mode === "mod-key",
  );
  const [opened, setOpened] = useState(false);
  const [openPending, setOpenPending] = useState(false);
  const openedRef = useRef(opened);
  openedRef.current = opened;
  const openTimerRef = useRef<number | null>(null);
  const closeTimerRef = useRef<number | null>(null);
  const targetNodeRef = useRef<HTMLElement | null>(null);
  const [targetNode, setTargetNode] = useState<HTMLElement | null>(null);
  const dropdownRef = useRef<HTMLDivElement | null>(null);

  const clearOpenTimer = useCallback(() => {
    if (openTimerRef.current !== null) {
      window.clearTimeout(openTimerRef.current);
      openTimerRef.current = null;
    }
    setOpenPending(false);
  }, []);

  const clearCloseTimer = useCallback(() => {
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
  }, []);

  const closeImmediately = useCallback(() => {
    clearOpenTimer();
    clearCloseTimer();
    setOpened(false);
  }, [clearCloseTimer, clearOpenTimer]);

  const scheduleClose = useCallback(() => {
    clearOpenTimer();
    if (!openedRef.current) return;
    if (closeDelay <= 0) {
      clearCloseTimer();
      setOpened(false);
      return;
    }
    // Preserve an already-running close timer so continuous pointer movement
    // outside the target and dropdown cannot keep postponing dismissal.
    if (closeTimerRef.current !== null) return;
    closeTimerRef.current = window.setTimeout(() => {
      closeTimerRef.current = null;
      setOpened(false);
    }, closeDelay);
  }, [clearCloseTimer, clearOpenTimer, closeDelay]);

  const hoverDisabled =
    isContextMenu ||
    disabled ||
    mode === "off" ||
    (mode === "mod-key" && !modHeld);

  const triggerHoverOpen = useCallback(() => {
    if (hoverDisabled) return;
    clearCloseTimer();
    if (openedRef.current) return;
    if (openDelay <= 0) {
      clearOpenTimer();
      setOpened(true);
      return;
    }
    if (openTimerRef.current !== null) return;
    setOpenPending(true);
    openTimerRef.current = window.setTimeout(() => {
      openTimerRef.current = null;
      setOpenPending(false);
      if (targetNodeRef.current && !targetNodeRef.current.isConnected) return;
      setOpened(true);
    }, openDelay);
  }, [clearCloseTimer, clearOpenTimer, hoverDisabled, openDelay]);

  useEffect(() => {
    closeImmediately();
  }, [trigger, disabled, closeImmediately]);

  useEffect(() => {
    if (!isContextMenu && hoverDisabled) {
      closeImmediately();
    }
  }, [hoverDisabled, isContextMenu, closeImmediately]);

  useEffect(
    () => () => {
      clearOpenTimer();
      clearCloseTimer();
    },
    [clearCloseTimer, clearOpenTimer],
  );

  // Lazy hover wrappers (e.g. Document Graph nodes) dispatch a non-bubbling
  // native `mouseenter` directly onto the target DOM node on mount; listen
  // natively alongside React's synthetic `onMouseEnter` so both paths open.
  useEffect(() => {
    const node = targetNode ?? targetNodeRef.current;
    if (isContextMenu || !node) return;
    const onNativeMouseEnter = () => {
      triggerHoverOpen();
    };
    node.addEventListener("mouseenter", onNativeMouseEnter);
    return () => {
      node.removeEventListener("mouseenter", onNativeMouseEnter);
    };
  }, [isContextMenu, targetNode, triggerHoverOpen]);

  useEffect(() => {
    if (!isContextMenu || !opened) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setOpened(false);
        if (
          document.activeElement instanceof HTMLElement &&
          targetNodeRef.current?.contains(document.activeElement)
        ) {
          document.activeElement.blur();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [isContextMenu, opened]);

  useEffect(() => {
    if (isContextMenu || (!opened && !openPending)) return;
    const isInsidePreview = (target: EventTarget | null) =>
      target instanceof Node &&
      Boolean(
        targetNodeRef.current?.contains(target) ||
        dropdownRef.current?.contains(target),
      );
    const onPointerDown = (event: Event) => {
      if (!isInsidePreview(event.target)) {
        closeImmediately();
      }
    };
    const onScroll = (event: Event) => {
      if (
        !(event.target instanceof Node) ||
        !dropdownRef.current?.contains(event.target)
      ) {
        closeImmediately();
      }
    };
    const onPointerMove = (event: Event) => {
      if (isInsidePreview(event.target)) {
        clearCloseTimer();
      } else {
        scheduleClose();
      }
    };
    window.addEventListener("blur", closeImmediately);
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("scroll", onScroll, true);
    document.addEventListener("pointermove", onPointerMove, { passive: true });
    document.documentElement.addEventListener("mouseleave", scheduleClose);
    return () => {
      window.removeEventListener("blur", closeImmediately);
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("scroll", onScroll, true);
      document.removeEventListener("pointermove", onPointerMove);
      document.documentElement.removeEventListener("mouseleave", scheduleClose);
    };
  }, [
    clearCloseTimer,
    closeImmediately,
    isContextMenu,
    opened,
    openPending,
    scheduleClose,
  ]);

  const handleClose = useCallback(() => {
    closeImmediately();
  }, [closeImmediately]);

  const handlePopoverChange = useCallback(
    (nextOpened: boolean) => {
      if (!nextOpened) {
        closeImmediately();
      } else if (!hoverDisabled) {
        clearCloseTimer();
        setOpened(true);
      }
    },
    [clearCloseTimer, closeImmediately, hoverDisabled],
  );

  const childElementForRef = children as ReactElement<{
    ref?: Ref<HTMLElement>;
  }>;
  const originalChildRef = childElementForRef.props.ref;
  const originalChildRefRef = useRef<Ref<HTMLElement> | undefined>(
    originalChildRef,
  );
  originalChildRefRef.current = originalChildRef;

  const setMergedTargetRef = useCallback((node: HTMLElement | null) => {
    targetNodeRef.current = node;
    setTargetNode(node);
    const childRef = originalChildRefRef.current;
    if (typeof childRef === "function") {
      childRef(node);
    } else if (childRef && "current" in childRef) {
      (childRef as { current: HTMLElement | null }).current = node;
    }
  }, []);

  if (isContextMenu) {
    const childElement = children as ReactElement<{
      onContextMenu?: (event: ReactMouseEvent<HTMLElement>) => void;
      ref?: Ref<HTMLElement>;
    }>;
    const target = cloneElement(childElement, {
      ref: setMergedTargetRef,
      onContextMenu: (event: ReactMouseEvent<HTMLElement>) => {
        childElement.props.onContextMenu?.(event);
        targetNodeRef.current = event.currentTarget;
        if (event.defaultPrevented || event.shiftKey || disabled) return;
        event.preventDefault();
        event.stopPropagation();
        setOpened(true);
      },
    });
    return (
      <Popover
        opened={opened}
        onChange={setOpened}
        width="22.5rem"
        position={position}
        returnFocus={false}
        withArrow
        withRoles={false}
        withinPortal
        closeOnEscape
        closeOnClickOutside
      >
        <PopoverTarget>{target}</PopoverTarget>
        <PopoverContent data-testid="reference-link-hover-card">
          {opened ? (
            <DocumentHoverPreviewBody
              pageId={pageId}
              params={params}
              title={title}
              Icon={Icon}
              state={state}
              onAction={handleClose}
            />
          ) : null}
        </PopoverContent>
      </Popover>
    );
  }

  const hoverChildElement = children as ReactElement<{
    onMouseEnter?: (event: ReactMouseEvent<HTMLElement>) => void;
    onMouseLeave?: (event: ReactMouseEvent<HTMLElement>) => void;
    ref?: Ref<HTMLElement>;
  }>;
  const hoverTarget = cloneElement(hoverChildElement, {
    ref: setMergedTargetRef,
    onMouseEnter: (event: ReactMouseEvent<HTMLElement>) => {
      hoverChildElement.props.onMouseEnter?.(event);
      targetNodeRef.current = event.currentTarget;
      triggerHoverOpen();
    },
    onMouseLeave: (event: ReactMouseEvent<HTMLElement>) => {
      hoverChildElement.props.onMouseLeave?.(event);
      scheduleClose();
    },
  });

  return (
    <Popover
      opened={opened}
      onChange={handlePopoverChange}
      width="22.5rem"
      position={position}
      returnFocus={false}
      withArrow
      // Target may be a generic container (e.g. a sidebar tree-row div) where
      // ARIA 1.2 forbids aria-expanded/aria-haspopup (WCAG 2.1 AA aria-allowed-attr).
      withRoles={false}
      withinPortal
      closeOnEscape
      closeOnClickOutside
    >
      <PopoverTarget>{hoverTarget}</PopoverTarget>
      <PopoverContent
        ref={dropdownRef}
        data-testid="reference-link-hover-card"
        onMouseEnter={clearCloseTimer}
        onMouseLeave={scheduleClose}
      >
        {opened ? (
          <DocumentHoverPreviewBody
            pageId={pageId}
            params={params}
            title={title}
            Icon={Icon}
            state={state}
            onAction={handleClose}
          />
        ) : null}
      </PopoverContent>
    </Popover>
  );
}
