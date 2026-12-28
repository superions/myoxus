// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { Box, Center, Flex, Group, SimpleGrid, Stack } from "@mantine/core";
import type { I18nInstance } from "@myoxus/i18n";
import {
  Children,
  cloneElement,
  Fragment,
  isValidElement,
  type ReactElement,
  type ReactNode,
} from "react";

const NON_INTERACTIVE_CONTAINERS = new Set<unknown>([
  Fragment,
  Box,
  Center,
  Flex,
  Group,
  SimpleGrid,
  Stack,
  "div",
  "span",
  "section",
  "article",
  "header",
  "footer",
  "nav",
  "aside",
  "main",
  "p",
  "ul",
  "ol",
  "li",
  "dl",
  "dt",
  "dd",
]);

export function reactNodeText(node: ReactNode): string | undefined {
  if (typeof node === "string" || typeof node === "number") {
    const text = String(node).trim();
    return text.length > 0 ? text : undefined;
  }
  if (Array.isArray(node)) {
    return node.map(reactNodeText).filter(Boolean).join(" ") || undefined;
  }
  if (isValidElement(node)) {
    return reactNodeText((node.props as { children?: ReactNode }).children);
  }
  return undefined;
}

export function withImplicitControlName(
  children: ReactNode,
  label: ReactNode,
): ReactNode {
  const name = reactNodeText(label);
  if (!name) return children;

  return Children.map(children, (child) => {
    if (!isValidElement(child)) return child;
    if (NON_INTERACTIVE_CONTAINERS.has(child.type)) return child;
    const props = child.props as Record<string, unknown>;
    if (
      props["aria-label"] !== undefined ||
      props["aria-labelledby"] !== undefined ||
      props.label !== undefined ||
      reactNodeText(props.children as ReactNode) !== undefined
    ) {
      return child;
    }
    return cloneElement(child as ReactElement<Record<string, unknown>>, {
      "aria-label": name,
    });
  });
}

export type FacadeI18nKey = Exclude<
  keyof I18nInstance,
  "t" | "exists" | "language" | "changeLanguage" | "on" | "off"
>;

/**
 * Resolve a typed `@myoxus/i18n` accessible label safely across runtime
 * instances, Admin `{ t }` mocks, and Core Proxy/partial object mocks.
 */
export function resolveFacadeI18n(
  i18n: I18nInstance | undefined,
  key: FacadeI18nKey,
): string {
  // Real `createI18nWrapper`, `vi-mock.ts`, and Admin `{ t }` mocks all define
  // `t` as an own property on the target, whereas Core `new Proxy({}, ...)`
  // test mocks do not and must resolve through `i18n[key]()`.
  if (
    i18n &&
    Object.prototype.hasOwnProperty.call(i18n, "t") &&
    typeof i18n.t === "function"
  ) {
    const viaT = i18n.t(key as never);
    if (typeof viaT === "string") {
      return viaT;
    }
  }
  const entry = i18n?.[key];
  if (typeof entry === "function") {
    return String((entry as () => unknown)());
  }
  return String(key);
}
