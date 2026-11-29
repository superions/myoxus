// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  PeekViewModalFrame,
  PeekViewModalOverlay,
  type PeekViewModalMode,
} from "@myoxus/ui-facade";
import {
  createContext,
  type ReactNode,
  useContext,
  useEffect,
  useRef,
} from "react";
import { createPortal } from "react-dom";

const InsidePeekViewContext = createContext(false);

export function useInsidePeekView(): boolean {
  return useContext(InsidePeekViewContext);
}

const CLOSE_BUTTON_SELECTOR =
  '[data-myoxus-ui-role="peek-view-modal-controls"] [data-action-name="close"]';

const ALL_DOCS_FOCUS_FALLBACK_SELECTOR =
  '[data-myoxus-ui-role="all-docs-scope"] input:checked, [data-myoxus-ui-role="all-documents-chip"] button';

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
) {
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
  readonly controls?: ReactNode;
  readonly targetElement?: HTMLElement | null;
  readonly testId?: string;
  readonly children?: ReactNode;
}

/**
 * Portal-hosted overlay frame for peek views with deterministic Escape/backdrop
 * dismissal and accessible focus entry and restoration.
 */
export function PeekViewModalContainer({
  open,
  onOpenChange,
  onExited,
  mode = "fit",
  dialogFrame = true,
  fullWidthLayout = false,
  controls,
  targetElement = null,
  testId = "peek-view-modal",
  children,
}: PeekViewModalContainerProps) {
  const frameRef = useRef<HTMLDivElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const wasOpenRef = useRef(false);

  useEffect(() => {
    if (open && !wasOpenRef.current) {
      wasOpenRef.current = true;
      previousFocusRef.current =
        document.activeElement instanceof HTMLElement
          ? document.activeElement
          : null;

      const raf = requestAnimationFrame(() => {
        const root = frameRef.current;
        if (!root) return;
        const closeControl = root.querySelector(CLOSE_BUTTON_SELECTOR);
        if (isElementFocusable(closeControl)) {
          closeControl.focus({ preventScroll: true });
          return;
        }
        const firstInteractive = root.querySelector(
          'button:not([disabled]), [href], input:not([disabled]), [tabindex]:not([tabindex="-1"])',
        );
        if (isElementFocusable(firstInteractive)) {
          firstInteractive.focus({ preventScroll: true });
        }
      });
      return () => cancelAnimationFrame(raf);
    }

    if (!open && wasOpenRef.current) {
      wasOpenRef.current = false;
      const opener = previousFocusRef.current;
      previousFocusRef.current = null;
      restoreFocusAfterClose(opener, targetElement);
      onExited?.();
    }
    return undefined;
  }, [onExited, open, targetElement]);

  useEffect(() => {
    if (!open) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented) {
        event.preventDefault();
        onOpenChange(false);
      }
    };
    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, [onOpenChange, open]);

  if (!open) return null;

  return createPortal(
    <InsidePeekViewContext.Provider value={true}>
      <PeekViewModalOverlay
        animationState="entered"
        onClick={() => onOpenChange(false)}
      />
      <PeekViewModalFrame
        ref={frameRef}
        mode={mode}
        animationState="entered"
        mobile={BUILD_CONFIG.isMobileEdition}
        fullWidthLayout={fullWidthLayout}
        dialogFrame={dialogFrame}
        controls={controls}
        data-testid={testId}
      >
        {children}
      </PeekViewModalFrame>
    </InsidePeekViewContext.Provider>,
    document.body,
  );
}
