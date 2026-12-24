// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useMergedRef } from "@mantine/hooks";
import {
  Spotlight as MantineSpotlight,
  SpotlightAction as MantineSpotlightAction,
  SpotlightRoot as MantineSpotlightRoot,
  type SpotlightActionProps,
  type SpotlightProps,
  type SpotlightRootProps,
} from "@mantine/spotlight";
import { forwardRef, useLayoutEffect, useRef } from "react";

import "./spotlight.css";

/**
 * Route `aria-label` / `aria-labelledby` onto Mantine Spotlight's `role="dialog"`
 * content element instead of the unroled outer `<div class="mantine-Spotlight-root">`
 * (which triggers WCAG `aria-prohibited-attr` when present on a generic `<div>`).
 */
function mergeDialogAriaLabel<
  T extends {
    "aria-label"?: string;
    "aria-labelledby"?: string;
    attributes?: SpotlightRootProps["attributes"];
  },
>({
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
  attributes,
  ...rest
}: T) {
  if (!ariaLabel && !ariaLabelledBy) {
    return { ...rest, attributes };
  }
  return {
    ...rest,
    attributes: {
      ...attributes,
      content: {
        ...(ariaLabel ? { "aria-label": ariaLabel } : undefined),
        ...(ariaLabelledBy ? { "aria-labelledby": ariaLabelledBy } : undefined),
        ...attributes?.content,
      },
    },
  };
}

export const Spotlight = forwardRef<HTMLDivElement, SpotlightProps>(
  function Spotlight(props, ref) {
    return <MantineSpotlight {...mergeDialogAriaLabel(props)} ref={ref} />;
  },
);

export const SpotlightRoot = forwardRef<HTMLDivElement, SpotlightRootProps>(
  function SpotlightRoot(props, ref) {
    return <MantineSpotlightRoot {...mergeDialogAriaLabel(props)} ref={ref} />;
  },
);

/**
 * Mantine's `SpotlightAction` destructures `id` without forwarding it to its
 * DOM button, breaking `aria-activedescendant` references in listbox palettes.
 * Sync or clear the rendered DOM `id` in a layout effect without bouncing `ref`.
 */
export const SpotlightAction = forwardRef<
  HTMLButtonElement,
  SpotlightActionProps
>(function SpotlightAction({ id, ...props }, ref) {
  const nodeRef = useRef<HTMLButtonElement | null>(null);
  const mergedRef = useMergedRef(nodeRef, ref);

  useLayoutEffect(() => {
    const node = nodeRef.current;
    if (!node) return;
    if (id) {
      node.id = id;
    } else {
      node.removeAttribute("id");
    }
  }, [id]);

  return <MantineSpotlightAction {...props} id={id} ref={mergedRef} />;
});

export {
  SpotlightActionsGroup,
  SpotlightActionsList,
  SpotlightEmpty,
  SpotlightFooter,
  SpotlightSearch,
  closeSpotlight,
  createSpotlight,
  createSpotlightStore,
  isActionsGroup,
  openSpotlight,
  spotlight,
  toggleSpotlight,
  useSpotlight,
  type SpotlightActionData,
  type SpotlightActionGroupData,
  type SpotlightActionProps,
  type SpotlightActionsGroupProps,
  type SpotlightActionsListProps,
  type SpotlightEmptyProps,
  type SpotlightFilterFunction,
  type SpotlightFooterProps,
  type SpotlightProps,
  type SpotlightRootProps,
  type SpotlightSearchProps,
  type SpotlightState,
  type SpotlightStore,
} from "@mantine/spotlight";
