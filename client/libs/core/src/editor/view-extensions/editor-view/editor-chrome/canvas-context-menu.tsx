// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import type { MyoxusIconExportName } from "@myoxus/icons/names";
import { notify } from "@myoxus/ui-facade";
import {
  EdgelessClipboardController,
  type EdgelessRootBlockComponent,
  duplicate,
} from "@virgultum/editor/blocks/root";
import { DefaultTool } from "@virgultum/editor/blocks/surface";
import { PanTool } from "@virgultum/editor/gfx/pointer";
import { NoteBlockModel, NoteDisplayMode } from "@virgultum/editor/model";
import type { SelectionAction } from "@virgultum/editor/shared/services";
import type { BlockComponent, EditorHost } from "@virgultum/editor/std";
import {
  GfxBlockElementModel,
  GfxControllerIdentifier,
  type GfxModel,
  type ReorderingDirection,
} from "@virgultum/editor/std/gfx";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";

import type {
  AIItemGroupConfig,
  AISubItemConfig,
} from "../../../ai/conversation/types";
import { buildActionGroupsForScope } from "../../../ai/engine/action-catalog";
import { CopilotTool } from "../../../ai/tool/copilot-tool";
import { AIPanelControllerIdentifier } from "../../../ai/widgets/ai-panel/controller";
import { filterAIItemGroup } from "../../../ai/widgets/ai-panel/utils";
import { EditorActionMenu } from "./action-menu";

interface MenuPosition {
  x: number;
  y: number;
}

interface PendingRightClick {
  startX: number;
  startY: number;
  dragged: boolean;
  sawContextMenu: boolean;
}

const DRAG_THRESHOLD_PX = 5;
const RECENT_RIGHT_DRAG_MS = 300;
const EXCLUDED_CONTEXT_TARGETS =
  ".widgets-container, edgeless-toolbar-widget, [role='menu'], [role='toolbar'], [data-myoxus-copilot-dock-menu], [data-testid='ai-panel-container'], [data-testid='selection-toolbar']";

function mapAISubItemsToSelectionActions(
  subs: AISubItemConfig[],
  host: EditorHost,
  close: () => void,
): SelectionAction[] {
  return subs.map((sub) => ({
    id: sub.testId ?? sub.type,
    label: sub.type,
    icon: sub.iconName,
    disabled: false,
    ...(sub.subItem?.length
      ? {
          control: {
            type: "menu" as const,
            items: mapAISubItemsToSelectionActions(sub.subItem, host, close),
          },
        }
      : {
          run: () => {
            close();
            sub.handler?.(host);
          },
        }),
  }));
}

function mapAIGroupsToSelectionActions(
  groups: AIItemGroupConfig[],
  host: EditorHost,
  close: () => void,
): SelectionAction[] {
  return groups
    .filter((group) => group.items.length > 0)
    .map((group, index) => ({
      id: group.testId ?? `canvas-ai-group-${index}`,
      label: "",
      disabled: false,
      actions: group.items.map<SelectionAction>((item) => ({
        id: item.testId,
        label: item.beta ? `${item.name} (Beta)` : item.name,
        icon:
          item.iconName ??
          (typeof item.icon === "string"
            ? (item.icon as MyoxusIconExportName)
            : undefined),
        disabled: false,
        ...(item.subItem?.length
          ? {
              control: {
                type: "menu" as const,
                items: mapAISubItemsToSelectionActions(
                  item.subItem,
                  host,
                  close,
                ),
              },
            }
          : {
              run: () => {
                close();
                item.handler?.(host);
              },
            }),
      })),
    }));
}

async function pasteToCanvas(
  edgeless: BlockComponent,
  fallbackMessage: string,
): Promise<void> {
  if (typeof navigator === "undefined" || !navigator.clipboard) {
    notify({ title: fallbackMessage });
    return;
  }
  try {
    const dt = new DataTransfer();
    let populated = false;
    if (typeof navigator.clipboard.read === "function") {
      try {
        const items = await navigator.clipboard.read();
        for (const item of items) {
          for (const type of item.types) {
            if (
              type === "text/plain" ||
              type === "text/html" ||
              type.startsWith("web ")
            ) {
              const blob = await item.getType(type);
              dt.setData(type.replace(/^web /, ""), await blob.text());
              populated = true;
            }
          }
        }
      } catch {
        // Fall back to readText when rich clipboard read is restricted.
      }
    }
    if (!populated && typeof navigator.clipboard.readText === "function") {
      const text = await navigator.clipboard.readText();
      if (text) {
        dt.setData("text/plain", text);
        populated = true;
      }
    }
    if (!populated) {
      notify({ title: fallbackMessage });
      return;
    }
    const event = new ClipboardEvent("paste", {
      clipboardData: dt,
      bubbles: true,
      cancelable: true,
    });
    edgeless.dispatchEvent(event);
  } catch {
    notify({ title: fallbackMessage });
  }
}

/**
 * Plain right-click context menu for the Edgeless canvas.
 *
 * Keeps right-click drag dedicated to the Copilot AI marquee across macOS
 * (where `contextmenu` fires on pointerdown) and Linux/Windows (where it fires
 * on pointerup), while exposing context-relevant Canvas actions and filtered AI
 * actions through `EditorActionMenu`.
 */
export function EditorCanvasContextMenu({
  edgeless,
}: {
  edgeless: BlockComponent;
}) {
  const t = useI18n();
  const [position, setPosition] = useState<MenuPosition | null>(null);
  const [hasHitElement, setHasHitElement] = useState(false);
  const pendingRightClickRef = useRef<PendingRightClick | null>(null);
  const menuRef = useRef<HTMLElement | null>(null);

  const gfx = edgeless.std.get(GfxControllerIdentifier);
  const enableAI = Boolean(
    edgeless.std.getOptional(AIPanelControllerIdentifier),
  );
  const getCopilotTool = useCallback((): CopilotTool | null => {
    try {
      return gfx.tool.get(CopilotTool);
    } catch {
      return null;
    }
  }, [gfx]);
  const close = useCallback(() => {
    setPosition(null);
  }, []);

  const openAt = useCallback(
    (clientX: number, clientY: number) => {
      const rect = edgeless.getBoundingClientRect();
      const [modelX, modelY] = gfx.viewport.toModelCoord(
        clientX - rect.left,
        clientY - rect.top,
      );
      const hit = gfx.getElementByPoint(modelX, modelY);
      if (hit) {
        const alreadySelected = gfx.selection.selectedElements.some(
          (el) => el.id === hit.id,
        );
        if (!alreadySelected) {
          gfx.selection.set({ elements: [hit.id], editing: false });
        }
        setHasHitElement(true);
      } else {
        if (!gfx.selection.empty) {
          gfx.selection.clear();
        }
        setHasHitElement(false);
      }
      setPosition({ x: clientX, y: clientY });
    },
    [edgeless, gfx],
  );

  useEffect(() => {
    const isExcludedTarget = (target: EventTarget | null) =>
      target instanceof Element &&
      Boolean(target.closest(EXCLUDED_CONTEXT_TARGETS));

    const onPointerDown = (event: PointerEvent) => {
      if (event.button !== 2) {
        pendingRightClickRef.current = null;
        return;
      }
      if (
        event.shiftKey ||
        gfx.selection.editing ||
        isExcludedTarget(event.target)
      ) {
        pendingRightClickRef.current = null;
        return;
      }
      pendingRightClickRef.current = {
        startX: event.clientX,
        startY: event.clientY,
        dragged: false,
        sawContextMenu: false,
      };
    };

    const onPointerMove = (event: PointerEvent) => {
      const pending = pendingRightClickRef.current;
      if (!pending || pending.dragged) return;
      if (
        Math.hypot(
          event.clientX - pending.startX,
          event.clientY - pending.startY,
        ) > DRAG_THRESHOLD_PX
      ) {
        pending.dragged = true;
        setPosition(null);
      }
    };

    const onPointerUp = (event: PointerEvent) => {
      if (event.button !== 2) return;
      const pending = pendingRightClickRef.current;
      pendingRightClickRef.current = null;
      if (!pending || pending.dragged || !pending.sawContextMenu) return;
      if (gfx.selection.editing) return;
      const copilot = getCopilotTool();
      if (
        copilot &&
        Date.now() - copilot.lastCompletedDragAt < RECENT_RIGHT_DRAG_MS
      ) {
        return;
      }
      openAt(event.clientX, event.clientY);
    };

    const onContextMenu = (event: MouseEvent) => {
      if (
        event.defaultPrevented ||
        event.shiftKey ||
        gfx.selection.editing ||
        isExcludedTarget(event.target)
      ) {
        return;
      }
      event.preventDefault();
      const copilot = getCopilotTool();
      if (
        copilot &&
        Date.now() - copilot.lastCompletedDragAt < RECENT_RIGHT_DRAG_MS
      ) {
        return;
      }
      const pending = pendingRightClickRef.current;
      if (pending) {
        if (pending.dragged) return;
        // On macOS, contextmenu fires on pointerdown before pointerup; defer
        // opening until pointerup confirms the user did not right-drag.
        pending.sawContextMenu = true;
        return;
      }
      openAt(event.clientX, event.clientY);
    };

    edgeless.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    edgeless.addEventListener("contextmenu", onContextMenu);
    return () => {
      edgeless.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      edgeless.removeEventListener("contextmenu", onContextMenu);
    };
  }, [edgeless, getCopilotTool, gfx, openAt]);

  useEffect(() => {
    if (!position) return;
    const onPointerDownOutside = (event: PointerEvent) => {
      if (
        event.target instanceof Node &&
        menuRef.current?.contains(event.target)
      ) {
        return;
      }
      if (
        event.target instanceof Element &&
        event.target.closest("[data-myoxus-ui-role='menu-sub-content']")
      ) {
        return;
      }
      close();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    const sub = gfx.viewport.viewportUpdated.subscribe(close);
    document.addEventListener("pointerdown", onPointerDownOutside, true);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      sub.unsubscribe();
      document.removeEventListener("pointerdown", onPointerDownOutside, true);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [close, gfx, position]);

  const actions = useMemo<SelectionAction[]>(() => {
    if (!position) return [];
    const readonly = edgeless.store.readonly;
    const selected: GfxModel[] = hasHitElement
      ? gfx.selection.selectedElements
      : [];
    const anyLocked = selected.some((el) => el.isLocked());
    const allLocked =
      selected.length > 0 && selected.every((el) => el.isLocked());
    const rootComponent = edgeless as unknown as EdgelessRootBlockComponent;
    const groups: SelectionAction[] = [];

    const reorder = (direction: ReorderingDirection) => {
      close();
      if (readonly || !selected.length) return;
      edgeless.store.captureSync();
      for (const el of selected) {
        if (el.isLocked()) continue;
        const nextIndex = gfx.layer.getReorderedIndex(el, direction);
        if (el instanceof GfxBlockElementModel) {
          edgeless.store.transact(() => {
            el.index = nextIndex;
          });
        } else {
          el.index = nextIndex;
        }
      }
      edgeless.store.captureSync();
    };

    const deleteSelected = () => {
      close();
      if (readonly || !selected.length) return;
      const removable = selected.filter((el) => !el.isLocked());
      if (!removable.length) return;
      edgeless.store.captureSync();
      edgeless.store.transact(() => {
        for (const el of removable) {
          rootComponent.service.removeElement(el);
        }
      });
      gfx.selection.clear();
      edgeless.store.captureSync();
    };

    const selectAllElements = () => {
      close();
      const blocks = gfx.layer.blocks
        .filter(
          (block) =>
            block.group === null &&
            !(
              block instanceof NoteBlockModel &&
              block.props.displayMode === NoteDisplayMode.DocOnly
            ),
        )
        .map((block) => block.id);
      const primitives = gfx.layer.canvasElements
        .filter((el) => el.group === null)
        .map((el) => el.id);
      gfx.selection.set({
        elements: [...blocks, ...primitives],
        editing: false,
      });
    };

    if (selected.length > 0) {
      const clipboardItems: SelectionAction[] = [];
      if (!readonly && !allLocked) {
        clipboardItems.push({
          id: "canvas-ctx-cut",
          label: t["com.myoxus.context-menu.cut"](),
          icon: "ScissorsIcon",
          disabled: false,
          run: () => {
            edgeless.std.getOptional(EdgelessClipboardController)?.copy();
            deleteSelected();
          },
        });
      }
      clipboardItems.push({
        id: "canvas-ctx-copy",
        label: t["Copy"](),
        icon: "CopyIcon",
        disabled: false,
        run: () => {
          close();
          edgeless.std.getOptional(EdgelessClipboardController)?.copy();
        },
      });
      if (!readonly) {
        clipboardItems.push({
          id: "canvas-ctx-paste",
          label: t["com.myoxus.context-menu.paste"](),
          icon: "PasteIcon",
          disabled: false,
          run: () => {
            close();
            void pasteToCanvas(
              edgeless,
              t["com.myoxus.editor.context-menu.clipboard-read-blocked"](),
            );
          },
        });
        if (!allLocked) {
          clipboardItems.push({
            id: "canvas-ctx-duplicate",
            label: t["com.myoxus.editor.keyboard.duplicate"](),
            icon: "DuplicateIcon",
            disabled: false,
            run: () => {
              close();
              void duplicate(rootComponent, selected).catch(console.error);
            },
          });
        }
      }
      groups.push({
        id: "canvas-ctx-group-clipboard",
        label: "",
        disabled: false,
        actions: clipboardItems,
      });

      if (!readonly) {
        const arrangeItems: SelectionAction[] = [];
        if (!allLocked) {
          arrangeItems.push({
            id: "canvas-ctx-arrange",
            label: t["com.myoxus.editor.context-menu.arrange"](),
            icon: "LayerIcon",
            disabled: false,
            control: {
              type: "menu",
              items: [
                {
                  id: "canvas-ctx-bring-front",
                  label: t["com.myoxus.editor.toolbar.bring-to-front"](),
                  icon: "ArrowUpBigTopIcon",
                  disabled: false,
                  run: () => reorder("front"),
                },
                {
                  id: "canvas-ctx-bring-forward",
                  label: t["com.myoxus.editor.toolbar.bring-forward"](),
                  icon: "ArrowUpBigIcon",
                  disabled: false,
                  run: () => reorder("forward"),
                },
                {
                  id: "canvas-ctx-send-backward",
                  label: t["com.myoxus.editor.toolbar.send-backward"](),
                  icon: "ArrowDownBigIcon",
                  disabled: false,
                  run: () => reorder("backward"),
                },
                {
                  id: "canvas-ctx-send-back",
                  label: t["com.myoxus.editor.toolbar.send-to-back"](),
                  icon: "ArrowDownBigBottomIcon",
                  disabled: false,
                  run: () => reorder("back"),
                },
              ],
            },
          });
        }
        arrangeItems.push({
          id: anyLocked ? "canvas-ctx-unlock" : "canvas-ctx-lock",
          label: anyLocked
            ? t["com.myoxus.editor.context-menu.unlock"]()
            : t["com.myoxus.editor.toolbar.lock"](),
          icon: anyLocked ? "UnlockIcon" : "LockIcon",
          disabled: false,
          run: () => {
            close();
            edgeless.store.captureSync();
            edgeless.store.transact(() => {
              for (const el of selected) {
                if (anyLocked) el.unlock();
                else el.lock();
              }
            });
            edgeless.store.captureSync();
          },
        });
        groups.push({
          id: "canvas-ctx-group-arrange",
          label: "",
          disabled: false,
          actions: arrangeItems,
        });
      }
    } else {
      const bgItems: SelectionAction[] = [];
      if (!readonly) {
        bgItems.push({
          id: "canvas-ctx-paste",
          label: t["com.myoxus.context-menu.paste"](),
          icon: "PasteIcon",
          disabled: false,
          run: () => {
            close();
            void pasteToCanvas(
              edgeless,
              t["com.myoxus.editor.context-menu.clipboard-read-blocked"](),
            );
          },
        });
      }
      bgItems.push({
        id: "canvas-ctx-select-all",
        label: t["com.myoxus.keyboardShortcuts.selectAll"](),
        icon: "SelectionIcon",
        disabled: false,
        run: selectAllElements,
      });
      groups.push({
        id: "canvas-ctx-group-bg",
        label: "",
        disabled: false,
        actions: bgItems,
      });

      const isPan = gfx.tool.currentToolName$.peek() === "pan";
      groups.push({
        id: "canvas-ctx-group-view",
        label: "",
        disabled: false,
        actions: [
          {
            id: isPan ? "canvas-ctx-tool-select" : "canvas-ctx-tool-hand",
            label: isPan
              ? t["com.myoxus.editor.context-menu.canvas-tool-select"]()
              : t["com.myoxus.editor.context-menu.canvas-tool-hand"](),
            icon: isPan ? "SelectIcon" : "HandIcon",
            shortcut: isPan ? "V" : "H",
            disabled: false,
            run: () => {
              close();
              if (isPan) gfx.tool.setTool(DefaultTool);
              else gfx.tool.setTool(PanTool, { panning: false });
            },
          },
          {
            id: "canvas-ctx-fit-screen",
            label: t["com.myoxus.editor.zoom.fit-to-screen"](),
            icon: "ExpandFullIcon",
            disabled: gfx.viewport.locked,
            run: () => {
              close();
              gfx.fitToScreen();
            },
          },
          {
            id: "canvas-ctx-zoom-100",
            label: t["com.myoxus.keyboardShortcuts.zoomTo100"](),
            icon: "ResetIcon",
            disabled: gfx.viewport.locked,
            run: () => {
              close();
              gfx.viewport.smoothZoom(1);
            },
          },
        ],
      });
    }

    if (enableAI && !readonly) {
      const filteredAI = filterAIItemGroup(
        edgeless.host,
        buildActionGroupsForScope("canvas", null, t),
      );
      const aiMenuItems = mapAIGroupsToSelectionActions(
        filteredAI,
        edgeless.host,
        close,
      );
      if (aiMenuItems.length > 0) {
        groups.push({
          id: "canvas-ctx-group-ai",
          label: "",
          disabled: false,
          actions: [
            {
              id: "canvas-ctx-ai",
              label: t["com.myoxus.editor.toolbar.ask-ai"](),
              icon: "AiIcon",
              disabled: false,
              control: {
                type: "menu",
                items: aiMenuItems,
              },
            },
          ],
        });
      }
    }

    if (selected.length > 0 && !readonly && !allLocked) {
      groups.push({
        id: "canvas-ctx-group-danger",
        label: "",
        disabled: false,
        actions: [
          {
            id: "canvas-ctx-delete",
            label: t.Delete(),
            icon: "DeleteIcon",
            variant: "destructive",
            disabled: false,
            run: deleteSelected,
          },
        ],
      });
    }

    return groups;
  }, [close, edgeless, enableAI, gfx, hasHitElement, position, t]);

  if (!position || actions.length === 0) return null;

  // Portal to document.body so the fixed anchor uses viewport coordinates even
  // though the canvas dock toolbar ancestor applies CSS transforms.
  const menu = (
    <EditorActionMenu
      key={`${position.x}:${position.y}`}
      controls={{
        label: t["com.myoxus.editor.context-menu.canvas"](),
        actions,
        close,
        menuRef: (node) => {
          menuRef.current = node;
        },
        setAnchor: (node) => {
          if (node) {
            Object.assign(node.style, {
              position: "fixed",
              left: `${position.x}px`,
              top: `${position.y}px`,
              width: "0",
              height: "0",
              pointerEvents: "none",
            });
          }
        },
      }}
    />
  );

  return typeof document !== "undefined"
    ? createPortal(menu, document.body)
    : menu;
}
