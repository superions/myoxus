// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import { DocService } from "@myoxus/core/modules/doc";
import { isFlowchartStudioMeta } from "../flowchart-authoring/studio-meta";
import { EditorService } from "@myoxus/core/modules/editor";
import { useI18n } from "@myoxus/i18n";
import { MoreVerticalIcon } from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Group,
  IconButton,
  Menu,
  type MenuRef,
  Popover,
  PopoverContent,
  PopoverTarget,
  Divider,
} from "@myoxus/ui-facade";
import type {
  EditorSelectionControls,
  EditorSelectionState,
  SelectionAction,
} from "@virgultum/editor/shared/services";
import {
  type PointerEvent,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useSyncExternalStore,
} from "react";
import { SelectionActions } from "./block-actions";
import { TextFormatControl } from "./text-format";
import { SurfacePropertyControl } from "./surface-property";

const EDITOR_BOUNDARY_SELECTOR =
  ".myoxus-page-viewport, .myoxus-edgeless-viewport, [data-testid='workbench-view-body'], [data-page-renderer='page'], main";
const TOOLBAR_VIEWPORT_PADDING_PX = 8;

function resolveToolbarDropdown(
  floating: HTMLElement | null,
): HTMLElement | null {
  if (!floating) return null;
  return floating.closest<HTMLElement>(".mantine-Popover-dropdown") ?? floating;
}

function clampToolbarWithinEditorBoundary(
  anchor: HTMLElement | null,
  floating: HTMLElement | null,
) {
  const dropdown = resolveToolbarDropdown(floating);
  if (!anchor || !dropdown) return;
  const boundaryEl =
    anchor.closest<HTMLElement>(EDITOR_BOUNDARY_SELECTOR) ??
    anchor.ownerDocument.querySelector<HTMLElement>(EDITOR_BOUNDARY_SELECTOR);
  if (!boundaryEl) return;
  const boundary = boundaryEl.getBoundingClientRect();
  if (boundary.width <= 0) return;

  // Defensive cap for narrow Split-View panes so the toolbar stays inside the editor boundary.
  const maxWidth = Math.max(
    0,
    boundary.width - 2 * TOOLBAR_VIEWPORT_PADDING_PX,
  );
  const nextMaxWidth = `${Math.floor(maxWidth)}px`;
  if (dropdown.style.maxWidth !== nextMaxWidth) {
    dropdown.style.maxWidth = nextMaxWidth;
  }

  const rect = dropdown.getBoundingClientRect();
  if (rect.width <= 0) return;

  const minLeft = boundary.left + TOOLBAR_VIEWPORT_PADDING_PX;
  const maxRight = boundary.right - TOOLBAR_VIEWPORT_PADDING_PX;
  let shiftX = 0;
  if (rect.left < minLeft) {
    shiftX = minLeft - rect.left;
  } else if (rect.right > maxRight) {
    shiftX = Math.max(minLeft - rect.left, maxRight - rect.right);
  }
  if (Math.abs(shiftX) < 0.5) return;

  const parsedLeft = Number.parseFloat(dropdown.style.left);
  const baseLeft = Number.isFinite(parsedLeft) ? parsedLeft : rect.left;
  dropdown.style.left = `${baseLeft + shiftX}px`;
}

export function renderControl(
  action: SelectionAction,
  menu: boolean,
  afterAction?: () => void,
) {
  return action.control?.type === "choice" ||
    action.control?.type === "toggle" ? (
    <TextFormatControl action={action} labelled={menu} />
  ) : (
    <SurfacePropertyControl
      action={action}
      compact={!menu}
      afterAction={afterAction}
    />
  );
}
/**
 * Adapts a React-owned `EditorSelectionState` into stable `EditorSelectionControls`
 * for `EditorSelectionToolbar`'s `useSyncExternalStore`, preventing React #185
 * snapshot-identity loops and avoiding re-subscription churn across re-renders.
 */
export function useSelectionToolbarControls(
  snapshot: EditorSelectionState,
  handlers: Pick<
    EditorSelectionControls,
    "setAnchor" | "setFloating" | "activate" | "dismiss"
  >,
): EditorSelectionControls {
  const snapshotRef = useRef(snapshot);
  const handlersRef = useRef(handlers);
  const listenersRef = useRef(new Set<() => void>());
  handlersRef.current = handlers;

  useLayoutEffect(() => {
    if (Object.is(snapshotRef.current, snapshot)) return;
    snapshotRef.current = snapshot;
    for (const listener of listenersRef.current) listener();
  }, [snapshot]);

  return useMemo<EditorSelectionControls>(
    () => ({
      getSnapshot: () => snapshotRef.current,
      subscribe: (listener) => {
        listenersRef.current.add(listener);
        return () => {
          listenersRef.current.delete(listener);
        };
      },
      setAnchor: (node) => handlersRef.current.setAnchor(node),
      setFloating: (node) => handlersRef.current.setFloating(node),
      activate: () => handlersRef.current.activate(),
      dismiss: () => handlersRef.current.dismiss(),
    }),
    [],
  );
}

/** One portal under the owning editor tree; selection geometry stays in Virgultum. */
export function EditorSelectionToolbar({
  controls,
  openMore,
}: {
  controls: EditorSelectionControls;
  openMore?: () => void;
}) {
  const state = useSyncExternalStore(
    controls.subscribe,
    controls.getSnapshot,
    controls.getSnapshot,
  );
  const t = useI18n();
  const docService = useServiceOptional(DocService);
  const editorService = useServiceOptional(EditorService);
  const primaryMode = useLiveData(docService?.doc.primaryMode$);
  const docMeta = useLiveData(docService?.doc.meta$);
  const editorMode = useLiveData(editorService?.editor.mode$);
  const moreMenu = useRef<MenuRef>(null);
  const anchorRef = useRef<HTMLSpanElement | null>(null);
  const floatingRef = useRef<HTMLDivElement | null>(null);
  const clampCleanupRef = useRef<(() => void) | null>(null);

  const attachClampObserver = useCallback((node: HTMLDivElement | null) => {
    clampCleanupRef.current?.();
    clampCleanupRef.current = null;
    const dropdown = resolveToolbarDropdown(node);
    if (!dropdown) return;
    let clamping = false;
    const applyClamp = () => {
      if (clamping) return;
      clamping = true;
      try {
        clampToolbarWithinEditorBoundary(anchorRef.current, node);
      } finally {
        clamping = false;
      }
    };
    applyClamp();
    const raf = requestAnimationFrame(applyClamp);
    const observer = new MutationObserver(applyClamp);
    observer.observe(dropdown, {
      attributes: true,
      attributeFilter: ["style"],
    });
    const resizeObserver = new ResizeObserver(applyClamp);
    resizeObserver.observe(dropdown);
    clampCleanupRef.current = () => {
      cancelAnimationFrame(raf);
      observer.disconnect();
      resizeObserver.disconnect();
    };
  }, []);

  useEffect(
    () => () => {
      clampCleanupRef.current?.();
      clampCleanupRef.current = null;
    },
    [],
  );

  const setAnchor = useCallback(
    (node: HTMLSpanElement | null) => {
      anchorRef.current = node;
      controls.setAnchor(node);
      if (node && floatingRef.current) {
        clampToolbarWithinEditorBoundary(node, floatingRef.current);
      }
    },
    [controls],
  );

  const setFloating = useCallback(
    (node: HTMLDivElement | null) => {
      floatingRef.current = node;
      controls.setFloating(node);
      attachClampObserver(node);
    },
    [attachClampObserver, controls],
  );

  // Presentation and Flowchart studio modes own dedicated top authoring ribbons;
  // suppress the redundant floating whiteboard toolbar so content stays clear.
  if (
    (primaryMode === "presentation" || isFlowchartStudioMeta(docMeta)) &&
    editorMode === "edgeless"
  ) {
    return null;
  }

  // A dismissed canvas toolbar must stop intercepting gestures immediately.
  if (!state.open) return null;
  const preserveSelection = (event: PointerEvent) => {
    event.stopPropagation();
    if (
      !(event.target instanceof Element) ||
      !event.target.closest("input,select,textarea,[contenteditable='true']")
    )
      event.preventDefault();
  };
  return (
    <Popover
      opened={state.open}
      onChange={(opened) => {
        if (!opened) controls.dismiss();
      }}
      position={state.placement}
      floatingStrategy="fixed"
      fitViewport
      returnFocus={false}
      trapFocus={false}
      closeOnEscape={false}
      closeOnClickOutside={false}
    >
      <PopoverTarget>
        <span aria-hidden ref={setAnchor} />
      </PopoverTarget>
      <PopoverContent
        ref={setFloating}
        role="toolbar"
        aria-label={t["com.myoxus.editor.toolbar.selection"]()}
        data-testid="selection-toolbar"
        data-range-sync-exclude="true"
        onPointerDown={preserveSelection}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (
            event.key === "Escape" &&
            !event.defaultPrevented &&
            event.target instanceof Element &&
            !event.target.closest("[role=menu],[role=listbox]") &&
            event.target.closest("[data-myoxus-ui-role=popover-content]") ===
              event.currentTarget
          ) {
            event.stopPropagation();
            controls.dismiss();
          }
        }}
      >
        <Group key={state.key}>
          <SelectionActions
            actions={state.primary}
            afterAction={controls.activate}
            renderControl={renderControl}
          />
          {openMore ? (
            <>
              <Divider orientation="vertical" />
              <IconButton
                data-testid="selection-more"
                aria-label={t["com.myoxus.editor.toolbar.more"]()}
                tooltip={t["com.myoxus.editor.toolbar.more"]()}
                icon={<MoreVerticalIcon />}
                onClick={openMore}
              />
            </>
          ) : state.more.length ? (
            <>
              <Divider orientation="vertical" />
              <Menu
                ref={moreMenu}
                noPortal
                rootOptions={{
                  returnFocus: false,
                  onClose: () => requestAnimationFrame(controls.activate),
                }}
                items={
                  <SelectionActions
                    actions={state.more}
                    menu
                    afterAction={() => moreMenu.current?.changeOpen(false)}
                    renderControl={renderControl}
                  />
                }
              >
                <IconButton
                  data-testid="selection-more"
                  aria-label={t["com.myoxus.editor.toolbar.more"]()}
                  tooltip={t["com.myoxus.editor.toolbar.more"]()}
                  icon={<MoreVerticalIcon />}
                />
              </Menu>
            </>
          ) : null}
        </Group>
      </PopoverContent>
    </Popover>
  );
}
