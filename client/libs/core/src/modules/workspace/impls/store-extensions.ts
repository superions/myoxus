// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FeatureFlagService } from "@myoxus/core/modules/feature-flag";
import type { ExtensionType } from "@virgultum/editor/store";

export type DefaultStoreExtensionsResolver = (
  featureFlagService?: FeatureFlagService,
) => ExtensionType[];

let defaultStoreExtensionsResolver: DefaultStoreExtensionsResolver | undefined;

/**
 * Registers the Tier-1 Virgultum store-extension resolver used by `DocImpl.getStore()`.
 *
 * Keeping this indirection inside Tier-0 workspace code prevents the Browser Web
 * entry bundle from statically pulling Virgultum block/adapter store extensions
 * (and `dompurify`) before a workspace route loads Tier-1 features.
 */
export function registerDefaultStoreExtensionsResolver(
  resolver: DefaultStoreExtensionsResolver,
) {
  defaultStoreExtensionsResolver = resolver;
}

/**
 * Resolves the registered Virgultum store extensions for a workspace document.
 *
 * Fails closed if workspace features have not been initialized yet so documents
 * are never opened silently with an incomplete block schema.
 */
export function resolveDefaultStoreExtensions(
  featureFlagService?: FeatureFlagService,
): ExtensionType[] {
  if (!defaultStoreExtensionsResolver) {
    throw new Error(
      "Default Virgultum store extensions are not registered. Load workspace features before calling doc.getStore().",
    );
  }
  return defaultStoreExtensionsResolver(featureFlagService);
}
