// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useLiveData, useServiceOptional } from "@myoxus/infra";
import { Box, Modal, type PeekViewModalMode } from "@myoxus/ui-facade";
import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
} from "react";

import { EditorSettingService } from "../../editor-setting";

const InsidePeekViewContext = createContext(false);

export function useInsidePeekView(): boolean {
  return useContext(InsidePeekViewContext);
}

const CLOSE_BUTTON_SELECTOR =
  '[data-myoxus-ui-role="peek-view-modal-controls"] [data-action-name="close"]';

const ALL_DOCS_FOCUS_FALLBACK_SELECTOR =
  '[data-myoxus-ui-role="all-docs-scope"] input:checked, [data-myoxus-ui-role="all-documents-chip"] button';

const NESTED_OVERLAY_SELECTOR =
  '[role="menu"], [role="listbox"], [data-myoxus-ui-role="slash-menu"], [data-testid="slash-menu"]';

function isElementFocusable(element: Element | null): element is HTMLElement {
  if (!(element instanceof HTMLElement) || !element.isConnected) return false;
  if (
    element.hasAttribute("disabled") ||
    element.getAttribute("aria-disabled") === "true"
  ) {
    return false;
  }
  const style = window.getComputedStyle(element);
  return style.display !== "none" && style.visibility !== "hidden";
}

function restoreFocusAfterClose(
  opener: HTMLElement | null,
  anchor: HTMLElement | null,
  anchorItemKey: string | undefined,
  readingReturn: boolean,
) {
  if (readingReturn && window.location.pathname.endsWith("/all")) {
    const replacement = anchorItemKey
      ? [...document.querySelectorAll<HTMLElement>("[data-item-key]")].find(
          (node) => node.dataset.itemKey === anchorItemKey,
        )
      : undefined;
    const anchorMatches =
      anchor &&
      isElementFocusable(anchor) &&
      (!anchorItemKey ||
        anchor.closest<HTMLElement>("[data-item-key]")?.dataset.itemKey ===
          anchorItemKey);
    const target = anchorMatches
      ? anchor
      : (replacement ??
        document.querySelector<HTMLElement>(ALL_DOCS_FOCUS_FALLBACK_SELECTOR));
    if (isElementFocusable(target)) {
      target.focus({ preventScroll: true });
      return;
    }
  }
  if (isElementFocusable(opener)) {
    opener.focus({ preventScroll: true });
    return;
  }
  if (isElementFocusable(anchor)) {
    anchor.focus({ preventScroll: true });
    return;
  }
  const fallback = document.querySelector(ALL_DOCS_FOCUS_FALLBACK_SELECTOR);
  if (isElementFocusable(fallback)) {
    fallback.focus({ preventScroll: true });
  }
}

export interface PeekViewModalContainerProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly onExited?: () => void;
  readonly mode?: PeekViewModalMode;
  readonly dialogFrame?: boolean;
  readonly fullWidthLayout?: boolean;
  /** Focus the close button on open (used for read-only reading peeks, never editable docs). */
  readonly focusCloseOnOpen?: boolean;
  readonly controls?: ReactNode;
  readonly targetElement?: HTMLElement | null;
  readonly testId?: string;
  readonly children?: ReactNode;
}

/**
 * Mantine `<Modal>`-hosted overlay frame for peek views with backdrop
 * click-to-close, nested overlay/dialog Escape guards, full-width layout
 * reflection, and non-intrusive focus restoration.
 */
export function PeekViewModalContainer({
  open,
  onOpenChange,
  onExited,
  mode = "fit",
  dialogFrame = true,
  fullWidthLayout,
  focusCloseOnOpen = false,
  controls,
  targetElement = null,
  testId = "peek-view-modal",
  children,
}: PeekViewModalContainerProps) {
  const editorSettingService = useServiceOptional(EditorSettingService);
  const fullWidthSetting$ = useMemo(
    () =>
      editorSettingService?.editorSetting.settings$.selector(
        (s) => s.fullWidthLayout,
      ),
    [editorSettingService],
  );
  const fullWidthSetting = useLiveData(fullWidthSetting$);
  const resolvedFullWidth = fullWidthLayout ?? Boolean(fullWidthSetting);

  const wrapperRef = useRef<HTMLDivElement | null>(null);
  const previousFocusRef = useRef<{
    opener: HTMLElement | null;
    anchor: HTMLElement | null;
    itemKey: string | undefined;
    readingReturn: boolean;
  } | null>(null);
  const wasOpenRef = useRef(false);

  useEffect(() => {
    if (open && !wasOpenRef.current) {
      wasOpenRef.current = true;
      previousFocusRef.current = {
        opener:
          document.activeElement instanceof HTMLElement
            ? document.activeElement
            : null,
        anchor: targetElement,
        itemKey:
          targetElement?.closest<HTMLElement>("[data-item-key]")?.dataset
            .itemKey,
        readingReturn: focusCloseOnOpen,
      };

      if (!focusCloseOnOpen) {
        return undefined;
      }

      const raf = requestAnimationFrame(() => {
        const root = wrapperRef.current ?? document;
        const closeControl = root.querySelector(CLOSE_BUTTON_SELECTOR);
        if (isElementFocusable(closeControl)) {
          closeControl.focus({ preventScroll: true });
        }
      });
      return () => cancelAnimationFrame(raf);
    }

    if (!open && wasOpenRef.current) {
      wasOpenRef.current = false;
      const saved = previousFocusRef.current;
      previousFocusRef.current = null;
      if (saved) {
        restoreFocusAfterClose(
          saved.opener,
          saved.anchor,
          saved.itemKey,
          saved.readingReturn,
        );
      }
    }
    return undefined;
  }, [focusCloseOnOpen, open, targetElement]);

  const handleOpenChange = useCallback(
    (nextOpen: boolean) => {
      if (!nextOpen) {
        const ownModal = document.querySelector(
          `[data-testid="${CSS.escape(testId)}"]`,
        );
        const dialogs = Array.from(
          document.querySelectorAll('[role="dialog"]'),
        );
        const hasNestedDialog = dialogs.some(
          (dialog) => dialog !== ownModal && !dialog.contains(ownModal),
        );
        const hasNestedOverlay = Boolean(
          document.querySelector(NESTED_OVERLAY_SELECTOR),
        );
        if (hasNestedDialog || hasNestedOverlay) {
          return;
        }
      }
      onOpenChange(nextOpen);
    },
    [onOpenChange, testId],
  );

  const isFull = mode === "full";
  const width = isFull
    ? "100vw"
    : mode === "max"
      ? "calc(100vw - var(--mantine-spacing-2xl) * 2 - var(--mantine-spacing-md))"
      : "min(90vw, 80rem)";
  const height = isFull
    ? "100dvh"
    : mode === "max"
      ? "calc(100dvh - var(--mantine-spacing-2xl))"
      : "90dvh";

  return (
    <InsidePeekViewContext.Provider value={true}>
      <Modal
        open={open}
        onOpenChange={handleOpenChange}
        onExitTransitionEnd={onExited}
        withoutCloseButton
        returnFocus={false}
        fullScreen={isFull}
        width={width}
        height={height}
        contentWrapperStyle={{
          overflow: "visible",
          ...(dialogFrame
            ? undefined
            : {
                background: "transparent",
                backgroundColor: "transparent",
                boxShadow: "none",
              }),
        }}
        contentOptions={{
          "data-testid": testId,
          bodyPadding: "none",
          bodyOverflow: "visible",
          style: dialogFrame
            ? undefined
            : {
                background: "transparent",
                backgroundColor: "transparent",
                boxShadow: "none",
              },
        }}
      >
        <Box
          ref={wrapperRef}
          data-mode={mode}
          data-peek-view-wrapper
          data-full-width-layout={resolvedFullWidth ? "true" : undefined}
          data-dialog-frame={dialogFrame ? "true" : undefined}
          h="100%"
          pos="relative"
          w="100%"
        >
          <Box
            data-myoxus-ui-role="peek-view-modal-content-sizer"
            h="100%"
            style={{
              overflow: "hidden",
              borderRadius: dialogFrame ? "var(--mantine-radius-lg)" : 0,
            }}
          >
            {children}
          </Box>
          {controls ? (
            <Box
              data-myoxus-ui-role="peek-view-modal-controls"
              pos={mode === "fit" ? "absolute" : undefined}
              top={0}
              left="calc(100% + var(--mantine-spacing-sm))"
            >
              {controls}
            </Box>
          ) : null}
        </Box>
      </Modal>
    </InsidePeekViewContext.Provider>
  );
}
