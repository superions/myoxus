// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  type PopoverProps as MantineCorePopoverProps,
  Popover as MantinePopover,
} from "@mantine/core";
import { useMergedRef } from "@mantine/hooks";
import { cssVar } from "@myoxus/theme";
import {
  Children,
  createContext,
  forwardRef,
  type HTMLAttributes,
  isValidElement,
  type PropsWithChildren,
  type ReactNode,
  useContext,
  useMemo,
  useState,
} from "react";
import type { MenuContentOptions } from "./menu";
import { type RoleBoxProps } from "./helpers/ui-role";
import { useModalPortalTarget } from "./helpers/modal-context";

export type PopoverPortalTargetState = {
  readonly insidePopover: boolean;
  readonly target: HTMLElement | null;
};

const defaultPopoverPortalTargetState: PopoverPortalTargetState = {
  insidePopover: false,
  target: null,
};

const PopoverPortalTargetContext = createContext<PopoverPortalTargetState>(
  defaultPopoverPortalTargetState,
);

/** Exposes the enclosing Popover dropdown node so nested overlays stay inside its click-outside boundary. */
export function usePopoverPortalTarget() {
  return useContext(PopoverPortalTargetContext);
}

type NestedOverlayPortalInput = {
  readonly portalProps?: MantineCorePopoverProps["portalProps"];
  readonly withinPortal?: boolean;
  readonly zIndex?: MantineCorePopoverProps["zIndex"];
};

/**
 * Resolves portal ownership for nested overlays (Select, TagsInput, ColorInput,
 * DateInput) rendered inside a Popover or Modal. Inside a Popover, portals into
 * the Popover dropdown node (or stays inline before mount) so clicks never
 * dismiss the parent Popover while still escaping inner scroll containers.
 */
export function useNestedOverlayPortalProps(
  props?: NestedOverlayPortalInput,
  options?: { readonly defaultZIndex?: MantineCorePopoverProps["zIndex"] },
): Pick<MantineCorePopoverProps, "portalProps" | "withinPortal" | "zIndex"> {
  const modalTarget = useModalPortalTarget();
  const popoverPortal = usePopoverPortalTarget();
  const callerSpecifiedPortal =
    props?.withinPortal !== undefined ||
    props?.portalProps?.target !== undefined;

  if (popoverPortal.insidePopover && !callerSpecifiedPortal) {
    const zIndex =
      props?.zIndex ??
      (modalTarget
        ? "var(--mb-z-index)"
        : (options?.defaultZIndex ?? `calc(${cssVar("zIndexPopover")} + 1)`));
    return popoverPortal.target
      ? {
          portalProps: {
            ...props?.portalProps,
            target: popoverPortal.target,
          },
          zIndex,
        }
      : {
          withinPortal: false,
          ...(props?.portalProps ? { portalProps: props.portalProps } : null),
          zIndex,
        };
  }

  if (modalTarget && props?.withinPortal !== false) {
    return {
      portalProps: {
        target: modalTarget,
        ...props?.portalProps,
      },
      zIndex: props?.zIndex ?? "var(--mb-z-index)",
    };
  }

  const fallbackZIndex =
    props?.zIndex ??
    (modalTarget ? "var(--mb-z-index)" : options?.defaultZIndex);

  return {
    ...(props?.portalProps ? { portalProps: props.portalProps } : null),
    ...(props?.withinPortal !== undefined
      ? { withinPortal: props.withinPortal }
      : null),
    ...(fallbackZIndex !== undefined ? { zIndex: fallbackZIndex } : null),
  };
}

const pendingPopoverLimits = new WeakMap<
  HTMLElement,
  { height: number; width: number }
>();
export const popoverViewportMiddlewares = {
  flip: true,
  inline: false,
  shift: true,
  size: {
    // Match Mantine's native shift padding (use-popover) so a full-width
    // dropdown fits within the same clipping boundary, not five pixels beyond it.
    padding: 5,
    apply({ availableHeight, availableWidth, elements }) {
      const element = elements.floating;
      const pending = pendingPopoverLimits.has(element);
      pendingPopoverLimits.set(element, {
        height: availableHeight,
        width: availableWidth,
      });
      if (pending) return;
      // Modal scroll-lock restoration can change the available height during
      // Floating's ResizeObserver delivery. Resize its ScrollArea next frame,
      // using the latest limits, rather than triggering an undelivered loop.
      requestAnimationFrame(() => {
        const limits = pendingPopoverLimits.get(element)!;
        pendingPopoverLimits.delete(element);
        if (!element.isConnected) return;
        element.style.setProperty(
          "--myoxus-popover-available-height",
          `${limits.height}px`,
        );
        element.style.maxHeight = `${limits.height}px`;
        element.style.maxWidth = `${limits.width}px`;
      });
    },
  },
} satisfies MantineCorePopoverProps["middlewares"];

export function Popover({
  children,
  fitViewport,
  floatingStrategy,
  hideDetached,
  opened,
  open,
  onChange,
  onOpenChange,
  onExitTransitionEnd,
  width,
  contentMeasure,
  position = "bottom",
  offset,
  content,
  contentOptions,
  returnFocus,
  trapFocus,
  withArrow,
  withRoles,
  closeOnEscape,
  closeOnClickOutside,
  clickOutsideCapture,
  clickOutsideEvents,
  withinPortal,
  zIndex,
}: PropsWithChildren<{
  opened?: boolean;
  open?: boolean;
  fitViewport?: boolean;
  floatingStrategy?: MantineCorePopoverProps["floatingStrategy"];
  hideDetached?: MantineCorePopoverProps["hideDetached"];
  onChange?: (opened: boolean) => void;
  onOpenChange?: (opened: boolean) => void;
  /** Run after the native dropdown releases its focus trap. */
  onExitTransitionEnd?: () => void;
  width?: number | string;
  /** Literal document text uses half the themed document column; compact fits narrow field pickers. */
  contentMeasure?: "reading" | "compact";
  position?: MantineCorePopoverProps["position"];
  offset?: MantineCorePopoverProps["offset"];
  content?: ReactNode;
  contentOptions?: MenuContentOptions;
  returnFocus?: boolean;
  trapFocus?: boolean;
  withArrow?: boolean;
  /** Disable Mantine ARIA attribute cloning when the target is an inert layout anchor. */
  withRoles?: boolean;
  closeOnEscape?: boolean;
  closeOnClickOutside?: boolean;
  clickOutsideCapture?: MantineCorePopoverProps["clickOutsideCapture"];
  clickOutsideEvents?: MantineCorePopoverProps["clickOutsideEvents"];
  /** Keep measured controls under their DOM owner when required (for example
   * canvas handles). Omitted preserves native modal-aware portal ownership. */
  withinPortal?: boolean;
  zIndex?: string | number;
}>) {
  // Keep modal/drawer overlays inside their root portal owner so they escape
  // inner `overflow-y: auto` / `transform` scroll containers while layering
  // above the modal/drawer overlay and staying within its focus boundary.
  // Nested Popovers similarly stay inside their parent Popover dropdown so
  // pointer interactions do not dismiss the enclosing Popover.
  const modalPortalTarget = useModalPortalTarget();
  const parentPopoverPortal = usePopoverPortalTarget();
  const insideModal = modalPortalTarget !== undefined;
  const nestedInPopover =
    parentPopoverPortal.insidePopover && withinPortal === undefined;
  const resolvedWithinPortal = nestedInPopover
    ? parentPopoverPortal.target !== null
    : (withinPortal ?? true);
  const resolvedPortalProps = nestedInPopover
    ? parentPopoverPortal.target
      ? { target: parentPopoverPortal.target }
      : undefined
    : withinPortal !== false && modalPortalTarget
      ? { target: modalPortalTarget }
      : undefined;
  const isLegacyShorthand = content !== undefined;
  const declaredTarget = isLegacyShorthand
    ? children
    : Children.toArray(children).find(
        (child) =>
          isValidElement<PropsWithChildren>(child) &&
          child.type === PopoverTarget,
      );
  const target =
    !isLegacyShorthand && isValidElement<PropsWithChildren>(declaredTarget)
      ? declaredTarget.props.children
      : declaredTarget;
  // Mantine forwards root data attributes onto its target. Preserve an object's
  // semantic role so opening a popover cannot erase renderer geometry selectors.
  const targetRole = isValidElement<{ "data-myoxus-ui-role"?: string }>(target)
    ? target.props["data-myoxus-ui-role"]
    : undefined;
  return (
    <MantinePopover
      withinPortal={resolvedWithinPortal}
      portalProps={resolvedPortalProps}
      opened={opened ?? open}
      onChange={(nextOpened) => {
        onChange?.(nextOpened);
        onOpenChange?.(nextOpened);
      }}
      onExitTransitionEnd={onExitTransitionEnd}
      width={
        width ??
        (contentMeasure === "reading"
          ? "calc(var(--myoxus-editor-width) / 2)"
          : contentMeasure === "compact"
            ? "18rem"
            : undefined)
      }
      position={position}
      offset={offset}
      floatingStrategy={floatingStrategy ?? (insideModal ? "fixed" : undefined)}
      hideDetached={hideDetached}
      middlewares={
        (fitViewport ?? insideModal) ? popoverViewportMiddlewares : undefined
      }
      returnFocus={returnFocus}
      trapFocus={trapFocus}
      withArrow={withArrow}
      withRoles={withRoles}
      closeOnEscape={closeOnEscape}
      closeOnClickOutside={closeOnClickOutside}
      clickOutsideCapture={clickOutsideCapture}
      clickOutsideEvents={clickOutsideEvents}
      zIndex={
        zIndex ??
        (insideModal
          ? "calc(var(--mb-z-index, var(--myoxus-z-index-modal)) + 1)"
          : nestedInPopover
            ? `calc(${cssVar("zIndexPopover")} + 1)`
            : undefined)
      }
      data-myoxus-ui-role={
        withRoles === false ? targetRole : (targetRole ?? "popover")
      }
    >
      {isLegacyShorthand ? (
        <>
          <MantinePopover.Target>{children}</MantinePopover.Target>
          <PopoverContent
            className={contentOptions?.className}
            style={contentOptions?.style}
          >
            {content}
          </PopoverContent>
        </>
      ) : (
        children
      )}
    </MantinePopover>
  );
}

export function PopoverTarget({ children }: PropsWithChildren) {
  return <MantinePopover.Target>{children}</MantinePopover.Target>;
}

export const PopoverContent = forwardRef<
  HTMLDivElement,
  RoleBoxProps &
    Pick<HTMLAttributes<HTMLDivElement>, "onMouseEnter" | "onMouseLeave">
>(function PopoverContent({ children, className, style, ...props }, ref) {
  const [dropdownNode, setDropdownNode] = useState<HTMLDivElement | null>(null);
  const mergedRef = useMergedRef(setDropdownNode, ref);
  const portalContextValue = useMemo<PopoverPortalTargetState>(
    () => ({ insidePopover: true, target: dropdownNode }),
    [dropdownNode],
  );
  return (
    <MantinePopover.Dropdown
      {...props}
      ref={mergedRef}
      className={className}
      style={style}
      data-myoxus-ui-role="popover-content"
    >
      <PopoverPortalTargetContext.Provider value={portalContextValue}>
        {children}
      </PopoverPortalTargetContext.Provider>
    </MantinePopover.Dropdown>
  );
});
