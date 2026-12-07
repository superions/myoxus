// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { useI18n } from "@myoxus/i18n";
import {
  EyeIcon,
  EyeOffIcon,
  PlusIcon,
  PresentationIcon,
  SparklesIcon,
} from "@myoxus/icons/react";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import {
  Badge,
  Box,
  Button,
  DropIndicator,
  EmptyState,
  Group,
  IconButton,
  MyoxusSegmentedControl,
  MyoxusText,
  Paper,
  Popover,
  PopoverContent,
  PopoverTarget,
  ReferenceCard,
  RowInput,
  Select,
  Stack,
} from "@myoxus/ui-facade";
import type {
  FrameNavigatorController,
  FrameNavigatorItem,
} from "@virgultum/editor/fragments/frame-panel";
import type {
  SlideTransition,
  SlideTransitionDirection,
  SlideTransitionType,
} from "@virgultum/editor/std/gfx";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type MouseEvent as ReactMouseEvent,
} from "react";

const DRAG_THRESHOLD_PX = 5;
const TRANSITION_DURATION_OPTIONS = [
  { value: "300", label: "300 ms" },
  { value: "500", label: "500 ms" },
  { value: "800", label: "800 ms" },
];

function transitionTypeLabel(
  t: ReturnType<typeof useI18n>,
  type: SlideTransitionType,
): string {
  switch (type) {
    case "fade":
      return t["com.myoxus.sidebar.frame.transition.type.fade"]();
    case "push":
      return t["com.myoxus.sidebar.frame.transition.type.push"]();
    case "wipe":
      return t["com.myoxus.sidebar.frame.transition.type.wipe"]();
    case "zoom":
      return t["com.myoxus.sidebar.frame.transition.type.zoom"]();
    case "pan":
      return t["com.myoxus.sidebar.frame.transition.type.pan"]();
    case "morph":
      return t["com.myoxus.sidebar.frame.transition.type.morph"]();
    case "none":
    default:
      return t["com.myoxus.sidebar.frame.transition.type.none"]();
  }
}

function FramePreviewSlot({
  controller,
  frameId,
}: {
  controller: FrameNavigatorController;
  frameId: string;
}) {
  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    // Keep miniature slide previews out of the accessibility tree and keyboard focus order.
    container.inert = true;

    // Reserve a stable 16:9 thumbnail box before lazy-mounting the live preview host so
    // scrolling a multi-slide deck never jumps layout or blocks the main thread.
    if (
      typeof IntersectionObserver === "undefined" ||
      container.getBoundingClientRect().width === 0
    ) {
      return controller.mountPreview(container, frameId);
    }

    let cleanupPreview: (() => void) | null = null;
    const ensurePlaceholder = () => {
      if (container.childElementCount > 0) return;
      const placeholder = container.ownerDocument.createElement("div");
      const width = container.clientWidth || 240;
      placeholder.style.width = "100%";
      placeholder.style.height = `${Math.max(1, Math.round((width * 9) / 16))}px`;
      container.replaceChildren(placeholder);
    };
    ensurePlaceholder();

    const observer = new IntersectionObserver(
      (entries) => {
        const visible = entries.some((entry) => entry.isIntersecting);
        if (visible) {
          if (!cleanupPreview) {
            cleanupPreview = controller.mountPreview(container, frameId);
          }
        } else if (cleanupPreview) {
          cleanupPreview();
          cleanupPreview = null;
          ensurePlaceholder();
        }
      },
      { rootMargin: "200px 0px" },
    );
    observer.observe(container);

    return () => {
      observer.disconnect();
      cleanupPreview?.();
      cleanupPreview = null;
    };
  }, [controller, frameId]);

  return <Box ref={containerRef} aria-hidden="true" />;
}

function FrameNavigatorCard({
  controller,
  item,
  readonly,
  dragging,
  dropEdge,
  metadataLabel,
  presentLabel,
  hideSlideLabel,
  showSlideLabel,
  shouldSuppressClick,
  onStartDrag,
  onEnterPresentation,
}: {
  controller: FrameNavigatorController;
  item: FrameNavigatorItem;
  readonly: boolean;
  dragging: boolean;
  dropEdge: "top" | "bottom" | null;
  metadataLabel: string;
  presentLabel: string;
  hideSlideLabel: string;
  showSlideLabel: string;
  shouldSuppressClick: () => boolean;
  onStartDrag: (
    event: ReactMouseEvent<HTMLDivElement>,
    frameId: string,
  ) => void;
  onEnterPresentation?: () => void;
}) {
  const t = useI18n();
  const [editing, setEditing] = useState(false);
  const [transitionOpen, setTransitionOpen] = useState(false);
  const [typeDropdownOpen, setTypeDropdownOpen] = useState(false);
  const [directionDropdownOpen, setDirectionDropdownOpen] = useState(false);
  const handleTransitionOpenChange = useCallback((opened: boolean) => {
    setTransitionOpen(opened);
    if (!opened) {
      setTypeDropdownOpen(false);
      setDirectionDropdownOpen(false);
    }
  }, []);
  const [draft, setDraft] = useState(item.title);
  const inputRef = useRef<HTMLInputElement>(null);
  const isComposingRef = useRef(false);

  const currentType: SlideTransitionType = item.transition?.type ?? "none";
  const currentDirection: SlideTransitionDirection =
    item.transition?.direction ?? "left";
  const currentDurationMs = item.transition?.durationMs ?? 500;
  const currentDuration = String(currentDurationMs);
  const needsDirection = currentType === "push" || currentType === "wipe";
  const hasActiveTransition = currentType !== "none";
  const transitionBaseLabel = t["com.myoxus.sidebar.frame.transition"]();
  const transitionTooltip = hasActiveTransition
    ? `${transitionBaseLabel}: ${transitionTypeLabel(t, currentType)} (${currentDurationMs} ms)`
    : transitionBaseLabel;

  useEffect(() => {
    if (!needsDirection) {
      setDirectionDropdownOpen(false);
    }
  }, [needsDirection]);

  useEffect(() => {
    if (!transitionOpen || readonly) {
      if (readonly) setTransitionOpen(false);
      setTypeDropdownOpen(false);
      setDirectionDropdownOpen(false);
    }
  }, [transitionOpen, readonly]);
  const durationOptions = useMemo(() => {
    if (
      TRANSITION_DURATION_OPTIONS.some((opt) => opt.value === currentDuration)
    ) {
      return TRANSITION_DURATION_OPTIONS;
    }
    return [
      ...TRANSITION_DURATION_OPTIONS,
      { value: currentDuration, label: `${currentDurationMs} ms` },
    ].sort((a, b) => Number(a.value) - Number(b.value));
  }, [currentDuration, currentDurationMs]);

  const updateTransition = useCallback(
    (patch: Partial<SlideTransition>) => {
      const nextType = patch.type ?? currentType;
      if (nextType === "none") {
        controller.setTransition(item.id, undefined);
        return;
      }
      const nextDuration =
        patch.durationMs ?? item.transition?.durationMs ?? 500;
      const nextDirection =
        nextType === "push" || nextType === "wipe"
          ? (patch.direction ?? currentDirection)
          : undefined;
      controller.setTransition(item.id, {
        type: nextType,
        durationMs: nextDuration,
        ...(nextDirection ? { direction: nextDirection } : {}),
      });
    },
    [controller, currentDirection, currentType, item.id, item.transition],
  );

  useEffect(() => {
    if (!editing) setDraft(item.title);
  }, [editing, item.title]);

  useEffect(() => {
    if (editing) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [editing]);

  const commitRename = useCallback(() => {
    setEditing(false);
    controller.renameFrame(item.id, draft);
  }, [controller, draft, item.id]);

  return (
    <Box
      pos="relative"
      data-frame-id={item.id}
      style={dragging && item.selected ? { opacity: 0.5 } : undefined}
    >
      <ReferenceCard
        size="preview"
        contained
        selected={item.selected}
        data-testid="frame-navigator-card"
        metadata={metadataLabel}
        actions={
          <Group wrap="nowrap">
            {!readonly ? (
              <Popover
                opened={transitionOpen}
                onChange={handleTransitionOpenChange}
                closeOnEscape={
                  !typeDropdownOpen &&
                  !(needsDirection && directionDropdownOpen)
                }
                position="bottom-end"
              >
                <PopoverTarget>
                  <IconButton
                    size="small"
                    variant={hasActiveTransition ? "soft" : "plain"}
                    aria-label={transitionTooltip}
                    tooltip={transitionOpen ? undefined : transitionTooltip}
                    tooltipOptions={{ side: "bottom" }}
                    data-testid="frame-navigator-transition-trigger"
                    data-active-transition={
                      hasActiveTransition ? currentType : undefined
                    }
                    onClick={(event) => {
                      event.stopPropagation();
                      handleTransitionOpenChange(!transitionOpen);
                    }}
                  >
                    <SparklesIcon />
                  </IconButton>
                </PopoverTarget>
                <PopoverContent onClick={(event) => event.stopPropagation()}>
                  <Stack data-testid="frame-navigator-transition-popover">
                    <Select
                      label={t["com.myoxus.sidebar.frame.transition.type"]()}
                      aria-label={t[
                        "com.myoxus.sidebar.frame.transition.type"
                      ]()}
                      comboboxProps={{ withinPortal: false }}
                      onDropdownOpen={() => setTypeDropdownOpen(true)}
                      onDropdownClose={() => setTypeDropdownOpen(false)}
                      value={currentType}
                      data={[
                        {
                          value: "none",
                          label: transitionTypeLabel(t, "none"),
                        },
                        {
                          value: "fade",
                          label: transitionTypeLabel(t, "fade"),
                        },
                        {
                          value: "push",
                          label: transitionTypeLabel(t, "push"),
                        },
                        {
                          value: "wipe",
                          label: transitionTypeLabel(t, "wipe"),
                        },
                        {
                          value: "zoom",
                          label: transitionTypeLabel(t, "zoom"),
                        },
                        {
                          value: "pan",
                          label: transitionTypeLabel(t, "pan"),
                        },
                        {
                          value: "morph",
                          label: transitionTypeLabel(t, "morph"),
                        },
                      ]}
                      onChange={(value) => {
                        if (value) {
                          updateTransition({
                            type: value as SlideTransitionType,
                          });
                        }
                      }}
                    />
                    {needsDirection ? (
                      <Select
                        label={t[
                          "com.myoxus.sidebar.frame.transition.direction"
                        ]()}
                        aria-label={t[
                          "com.myoxus.sidebar.frame.transition.direction"
                        ]()}
                        comboboxProps={{ withinPortal: false }}
                        onDropdownOpen={() => setDirectionDropdownOpen(true)}
                        onDropdownClose={() => setDirectionDropdownOpen(false)}
                        value={currentDirection}
                        data={[
                          {
                            value: "left",
                            label:
                              t[
                                "com.myoxus.sidebar.frame.transition.direction.left"
                              ](),
                          },
                          {
                            value: "right",
                            label:
                              t[
                                "com.myoxus.sidebar.frame.transition.direction.right"
                              ](),
                          },
                          {
                            value: "up",
                            label:
                              t[
                                "com.myoxus.sidebar.frame.transition.direction.up"
                              ](),
                          },
                          {
                            value: "down",
                            label:
                              t[
                                "com.myoxus.sidebar.frame.transition.direction.down"
                              ](),
                          },
                        ]}
                        onChange={(value) => {
                          if (value) {
                            updateTransition({
                              direction: value as SlideTransitionDirection,
                            });
                          }
                        }}
                      />
                    ) : null}
                    {currentType !== "none" ? (
                      <Stack>
                        <MyoxusText
                          component="span"
                          tone="secondary"
                          typographySlot="caption"
                        >
                          {t["com.myoxus.sidebar.frame.transition.duration"]()}
                        </MyoxusText>
                        <MyoxusSegmentedControl
                          layout="inline"
                          aria-label={t[
                            "com.myoxus.sidebar.frame.transition.duration"
                          ]()}
                          value={currentDuration}
                          data={durationOptions}
                          onChange={(value) =>
                            updateTransition({ durationMs: Number(value) })
                          }
                        />
                      </Stack>
                    ) : null}
                    <Button
                      variant="secondary"
                      data-testid="frame-transition-apply-all"
                      onClick={() => {
                        controller.applyTransitionToAll(item.transition);
                        handleTransitionOpenChange(false);
                      }}
                    >
                      {t["com.myoxus.sidebar.frame.transition.apply-all"]()}
                    </Button>
                  </Stack>
                </PopoverContent>
              </Popover>
            ) : hasActiveTransition ? (
              <IconButton
                size="small"
                variant="soft"
                withoutHover
                aria-label={transitionTooltip}
                tooltip={transitionTooltip}
                tooltipOptions={{ side: "bottom" }}
                data-testid="frame-navigator-transition-indicator"
                data-active-transition={currentType}
                onClick={(event) => event.stopPropagation()}
              >
                <SparklesIcon />
              </IconButton>
            ) : null}
            {!readonly ? (
              <IconButton
                size="small"
                variant={item.hidden ? "soft" : "plain"}
                aria-label={item.hidden ? showSlideLabel : hideSlideLabel}
                tooltip={item.hidden ? showSlideLabel : hideSlideLabel}
                tooltipOptions={{ side: "bottom" }}
                data-testid="frame-navigator-toggle-hidden"
                onClick={(event) => {
                  event.stopPropagation();
                  controller.toggleHidden(item.id);
                }}
              >
                {item.hidden ? <EyeIcon /> : <EyeOffIcon />}
              </IconButton>
            ) : null}
            <IconButton
              size="small"
              variant="plain"
              aria-label={presentLabel}
              tooltip={presentLabel}
              tooltipOptions={{ side: "bottom" }}
              data-testid="frame-navigator-present-slide"
              onClick={(event) => {
                event.stopPropagation();
                onEnterPresentation?.();
                controller.enterPresentationMode(item.id);
              }}
            >
              <PresentationIcon />
            </IconButton>
          </Group>
        }
        title={
          <Group
            wrap="nowrap"
            onClick={(event) => event.stopPropagation()}
            onDoubleClick={(event) => event.stopPropagation()}
          >
            <MyoxusText
              component="span"
              typographySlot="dense-label"
              tone="secondary"
            >
              {item.index + 1}
            </MyoxusText>
            {editing ? (
              <RowInput
                ref={inputRef}
                value={draft}
                onChange={(value) => setDraft(value)}
                onCompositionStart={() => {
                  isComposingRef.current = true;
                }}
                onCompositionEnd={() => {
                  isComposingRef.current = false;
                }}
                onBlur={commitRename}
                onKeyDown={(event) => {
                  event.stopPropagation();
                  if (
                    event.nativeEvent.isComposing ||
                    isComposingRef.current ||
                    event.key === "Process"
                  ) {
                    return;
                  }
                  if (event.key === "Enter") {
                    event.preventDefault();
                    commitRename();
                  } else if (event.key === "Escape") {
                    event.preventDefault();
                    setDraft(item.title);
                    setEditing(false);
                  }
                }}
              />
            ) : (
              <Box
                component="span"
                flex={1}
                miw={0}
                onDoubleClick={(event) => {
                  event.stopPropagation();
                  if (!readonly) setEditing(true);
                }}
              >
                <MyoxusText
                  component="span"
                  truncate
                  tone={item.hidden ? "secondary" : undefined}
                  typographySlot="body-small"
                >
                  {item.title}
                </MyoxusText>
              </Box>
            )}
          </Group>
        }
      >
        <Box
          pos="relative"
          data-testid="frame-preview-trigger"
          onClick={(event) => {
            event.stopPropagation();
            if (shouldSuppressClick()) return;
            controller.select(item.id, event.shiftKey);
          }}
          onDoubleClick={(event) => {
            event.stopPropagation();
            controller.fitFrame(item.id);
          }}
          onMouseDown={(event) => onStartDrag(event, item.id)}
        >
          <FramePreviewSlot controller={controller} frameId={item.id} />
        </Box>
      </ReferenceCard>
      {dropEdge ? <DropIndicator edge={dropEdge} /> : null}
    </Box>
  );
}

/**
 * Mantine-through-Facade frame navigator consuming {@link FrameNavigatorController}
 * directly without intermediate custom elements.
 */
export function EditorFrameNavigator({
  controller,
  emptyLabel,
  onEnterPresentation,
}: {
  controller: FrameNavigatorController;
  emptyLabel: string;
  onEnterPresentation?: () => void;
}) {
  const t = useI18n();
  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
  );
  const listRef = useRef<HTMLDivElement>(null);
  const justDraggedRef = useRef(false);
  const [dragging, setDragging] = useState(false);
  const [dropTarget, setDropTarget] = useState<{
    readonly frameId: string;
    readonly edge: "top" | "bottom";
  } | null>(null);
  const [dragGhost, setDragGhost] = useState<{
    readonly x: number;
    readonly y: number;
    readonly title: string;
    readonly count: number;
  } | null>(null);

  const mountedRef = useRef(true);
  const activeDragCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      activeDragCleanupRef.current?.();
      activeDragCleanupRef.current = null;
    };
  }, []);

  const shouldSuppressClick = useCallback(() => {
    if (!justDraggedRef.current) return false;
    justDraggedRef.current = false;
    return true;
  }, []);

  const handleStartDrag = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>, frameId: string) => {
      if (event.button !== 0 || state.readonly) return;
      event.preventDefault();
      activeDragCleanupRef.current?.();
      activeDragCleanupRef.current = null;

      const ownerDoc = event.currentTarget.ownerDocument;
      const startX = event.clientX;
      const startY = event.clientY;
      let active = false;
      let dropIndex: number | undefined;
      let ghostTitle = "";
      let ghostCount = 1;

      const onMouseMove = (moveEvent: MouseEvent) => {
        if (!active) {
          if (
            Math.abs(moveEvent.clientX - startX) < DRAG_THRESHOLD_PX &&
            Math.abs(moveEvent.clientY - startY) < DRAG_THRESHOLD_PX
          ) {
            return;
          }
          active = true;
          setDragging(true);
          if (!controller.getSnapshot().selectedIds.includes(frameId)) {
            controller.select(frameId, false);
          }
          const snap = controller.getSnapshot();
          const draggedItem = snap.frames.find((f) => f.id === frameId);
          ghostTitle = draggedItem?.title ?? "";
          ghostCount = Math.max(snap.selectedIds.length, 1);
        }

        setDragGhost({
          x: moveEvent.clientX + 12,
          y: moveEvent.clientY + 12,
          title: ghostTitle,
          count: ghostCount,
        });

        const listEl = listRef.current;
        if (!listEl) return;
        const listRect = listEl.getBoundingClientRect();
        if (
          moveEvent.clientX < listRect.left ||
          moveEvent.clientX > listRect.right ||
          moveEvent.clientY < listRect.top ||
          moveEvent.clientY > listRect.bottom
        ) {
          dropIndex = undefined;
          setDropTarget(null);
          return;
        }

        const cards = Array.from(
          listEl.querySelectorAll<HTMLElement>("[data-frame-id]"),
        );
        let targetIndex = cards.length;
        let nextDropTarget: {
          readonly frameId: string;
          readonly edge: "top" | "bottom";
        } | null = null;
        for (let i = 0; i < cards.length; i++) {
          const rect = cards[i].getBoundingClientRect();
          const midY = rect.top + rect.height / 2;
          const cardId = cards[i].dataset.frameId;
          if (moveEvent.clientY <= midY) {
            targetIndex = i;
            if (cardId) {
              nextDropTarget = { frameId: cardId, edge: "top" };
            }
            break;
          }
          if (cardId) {
            nextDropTarget = { frameId: cardId, edge: "bottom" };
          }
        }
        dropIndex = targetIndex;
        setDropTarget(nextDropTarget);
      };

      const ownerWin = ownerDoc.defaultView;

      const detachListeners = () => {
        ownerDoc.removeEventListener("mousemove", onMouseMove);
        ownerDoc.removeEventListener("mouseup", onMouseUp);
        ownerWin?.removeEventListener("blur", cancelDrag);
        if (activeDragCleanupRef.current === cancelDrag) {
          activeDragCleanupRef.current = null;
        }
      };

      const cancelDrag = () => {
        detachListeners();
        if (active && mountedRef.current) {
          active = false;
          dropIndex = undefined;
          setDragging(false);
          setDropTarget(null);
          setDragGhost(null);
        }
      };

      const onMouseUp = () => {
        detachListeners();
        if (active) {
          justDraggedRef.current = true;
          queueMicrotask(() => {
            requestAnimationFrame(() => {
              justDraggedRef.current = false;
            });
          });
          const selected = controller.getSnapshot().selectedIds;
          setDragging(false);
          setDropTarget(null);
          setDragGhost(null);
          if (dropIndex !== undefined) {
            controller.reorderFrames(selected, dropIndex);
          }
        }
      };

      activeDragCleanupRef.current = cancelDrag;
      ownerDoc.addEventListener("mousemove", onMouseMove);
      ownerDoc.addEventListener("mouseup", onMouseUp);
      ownerWin?.addEventListener("blur", cancelDrag);
    },
    [controller, state.readonly],
  );

  if (state.frames.length === 0) {
    return (
      <EmptyState
        title={emptyLabel}
        cta={
          !state.readonly ? (
            <Button
              data-testid="frame-navigator-add-slide"
              prefix={<PlusIcon />}
              onClick={() => controller.createSlideFrame()}
            >
              {t["com.myoxus.sidebar.frame.add-slide"]()}
            </Button>
          ) : undefined
        }
        media={
          <Box
            component="img"
            src={getArtworkUrl("presentation")}
            alt=""
            mah="7.5rem"
            maw="11rem"
            w="auto"
          />
        }
        data-testid="frame-navigator-empty"
      />
    );
  }

  const presentFromSlideLabel =
    t["com.myoxus.sidebar.frame.present-from-slide"]();
  const emptySlideLabel = t["com.myoxus.sidebar.frame.empty-slide"]();
  const hideSlideLabel = t["com.myoxus.sidebar.frame.hide-slide"]();
  const showSlideLabel = t["com.myoxus.sidebar.frame.show-slide"]();
  const hiddenBadgeLabel = t["com.myoxus.sidebar.frame.hidden-badge"]();

  return (
    <Stack
      ref={listRef}
      pos="relative"
      data-testid="frame-navigator-list"
      onClick={(event) => {
        if (shouldSuppressClick()) return;
        if (
          !(event.target as HTMLElement).closest(
            '[data-testid="frame-navigator-card"]',
          )
        ) {
          controller.clearSelection();
        }
      }}
    >
      {state.frames.map((item) => {
        const count = item.elementCount ?? 0;
        const baseMetadata =
          count === 0
            ? emptySlideLabel
            : count === 1
              ? t["com.myoxus.sidebar.frame.element-count_one"]({ count: 1 })
              : t["com.myoxus.sidebar.frame.element-count_other"]({ count });
        const metadataLabel = item.hidden
          ? `${baseMetadata} · ${hiddenBadgeLabel}`
          : baseMetadata;
        return (
          <FrameNavigatorCard
            key={item.id}
            controller={controller}
            item={item}
            readonly={state.readonly}
            dragging={dragging}
            dropEdge={dropTarget?.frameId === item.id ? dropTarget.edge : null}
            metadataLabel={metadataLabel}
            presentLabel={presentFromSlideLabel}
            hideSlideLabel={hideSlideLabel}
            showSlideLabel={showSlideLabel}
            shouldSuppressClick={shouldSuppressClick}
            onStartDrag={handleStartDrag}
            onEnterPresentation={onEnterPresentation}
          />
        );
      })}
      {dragGhost ? (
        <Paper
          withBorder
          shadow="md"
          p="xs"
          radius="md"
          data-testid="frame-drag-ghost"
          style={{
            position: "fixed",
            left: dragGhost.x,
            top: dragGhost.y,
            pointerEvents: "none",
            zIndex: "var(--myoxus-z-index-popover, 10000)",
            maxWidth: "15rem",
          }}
        >
          <Group gap="xs" wrap="nowrap">
            <MyoxusText truncate typographySlot="body-small">
              {dragGhost.title}
            </MyoxusText>
            {dragGhost.count > 1 ? (
              <Badge data-testid="frame-drag-count">{dragGhost.count}</Badge>
            ) : null}
          </Group>
        </Paper>
      ) : null}
    </Stack>
  );
}
