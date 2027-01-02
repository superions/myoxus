// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type AwarenessLike,
  TextDocSession,
  type TextDocSessionOptions,
} from "@virgultum/content/text-doc";
import type * as Y from "yjs";

/**
 * Minimal structural binding target matching `DocImpl` (`spaceDoc` +
 * `awarenessStore.awareness`) without requiring `<PageScopes>` or Virgultum
 * block `Store`.
 */
export interface TextDocBindingTarget {
  readonly id?: string;
  readonly spaceDoc: Y.Doc;
  readonly awarenessStore?: {
    readonly awareness: AwarenessLike;
  };
  readonly readonly?: boolean;
}

export interface CoreTextDocSessionOptions extends Omit<
  TextDocSessionOptions,
  "ensureRoot"
> {
  readonly ensureRoot?: boolean;
  readonly user?: {
    readonly name: string;
    readonly id?: string;
  };
}

/**
 * Thin `@myoxus/core` adapter binding a `DocImpl` (single `spaceDoc` +
 * awareness) to the protocol-agnostic `TextDocSession`.
 */
export function createTextDocSessionForDoc(
  doc: TextDocBindingTarget,
  options: CoreTextDocSessionOptions = {},
): TextDocSession {
  const awareness = doc.awarenessStore?.awareness;
  if (awareness && options.user) {
    awareness.setLocalStateField("user", {
      name: options.user.name,
      ...(options.user.id ? { id: options.user.id } : {}),
    });
  }

  return new TextDocSession(doc.spaceDoc, awareness, {
    ...options,
    actorName: options.actorName ?? options.user?.name,
    readonly: options.readonly ?? doc.readonly ?? false,
    // Do not mutate untouched remote docs before sync unless caller opts in.
    ensureRoot: options.ensureRoot ?? false,
  });
}
