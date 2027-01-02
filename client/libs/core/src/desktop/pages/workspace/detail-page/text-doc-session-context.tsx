// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { TextDocStaticOutlineItem } from "@myoxus/core/editor/virgultum/text-doc/outline-controller";
import type {
  TextDocMarkupViewMode,
  TextDocProtectedFlags,
} from "@myoxus/core/modules/text-doc/api";
import type { LiveData } from "@myoxus/infra";
import type { TextDocSession } from "@virgultum/content/text-doc";
import { createContext, type ReactNode, useContext } from "react";

export type TextDocViewMode = "print" | "edit";

export interface TextDocSessionContextValue {
  readonly docId: string;
  readonly workspaceId: string;
  readonly readonly: boolean;
  /** Live collaborative Myoxus session; `null` until `WD-06b` mounts the Edit Canvas. */
  readonly session: TextDocSession | null;
  readonly viewMode: TextDocViewMode;
  readonly markupMode: TextDocMarkupViewMode;
  readonly onMarkupModeChange: (next: TextDocMarkupViewMode) => void;
  readonly protectedFlags: TextDocProtectedFlags | null;
  readonly outlineEntries: readonly TextDocStaticOutlineItem[];
  readonly container$?: LiveData<HTMLElement | null>;
  readonly jumpToPage: (pageIndex: number) => void;
  readonly refreshPreview: () => void;
}

const TextDocSessionContext = createContext<TextDocSessionContextValue | null>(
  null,
);

/**
 * Shared route-scoped context linking `TextDocDetail` (Print Preview / Edit Canvas)
 * to `text-doc-sidecards.tsx` and the 4 Wave 3 sidecard modules (`styles`,
 * `find-replace`, `comments`, `review`) without coupling them to `<PageScopes>`.
 */
export function TextDocSessionProvider({
  value,
  children,
}: {
  readonly value: TextDocSessionContextValue;
  readonly children: ReactNode;
}) {
  return (
    <TextDocSessionContext.Provider value={value}>
      {children}
    </TextDocSessionContext.Provider>
  );
}

export function useTextDocSessionContext(): TextDocSessionContextValue | null {
  return useContext(TextDocSessionContext);
}

export function useTextDocSession(): TextDocSession | null {
  return useContext(TextDocSessionContext)?.session ?? null;
}
