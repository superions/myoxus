// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocStaticOutlineItem } from "@myoxus/core/editor/virgultum/word-doc/outline-controller";
import type {
  WordDocMarkupViewMode,
  WordDocProtectedFlags,
} from "@myoxus/core/modules/word-doc/api";
import type { LiveData } from "@myoxus/infra";
import type { WordDocSession } from "@virgultum/content/word-doc";
import { createContext, type ReactNode, useContext } from "react";

export type WordDocViewMode = "print" | "edit";

export interface WordDocSessionContextValue {
  readonly docId: string;
  readonly workspaceId: string;
  readonly readonly: boolean;
  /** Live collaborative WordCraft session; `null` until `WD-06b` mounts the Edit Canvas. */
  readonly session: WordDocSession | null;
  readonly viewMode: WordDocViewMode;
  readonly markupMode: WordDocMarkupViewMode;
  readonly onMarkupModeChange: (next: WordDocMarkupViewMode) => void;
  readonly protectedFlags: WordDocProtectedFlags | null;
  readonly outlineEntries: readonly WordDocStaticOutlineItem[];
  readonly container$?: LiveData<HTMLElement | null>;
  readonly jumpToPage: (pageIndex: number) => void;
  readonly refreshPreview: () => void;
}

const WordDocSessionContext = createContext<WordDocSessionContextValue | null>(
  null,
);

/**
 * Shared route-scoped context linking `WordDocDetail` (Print Preview / Edit Canvas)
 * to `word-doc-sidecards.tsx` and the 4 Wave 3 sidecard modules (`styles`,
 * `find-replace`, `comments`, `review`) without coupling them to `<PageScopes>`.
 */
export function WordDocSessionProvider({
  value,
  children,
}: {
  readonly value: WordDocSessionContextValue;
  readonly children: ReactNode;
}) {
  return (
    <WordDocSessionContext.Provider value={value}>
      {children}
    </WordDocSessionContext.Provider>
  );
}

export function useWordDocSessionContext(): WordDocSessionContextValue | null {
  return useContext(WordDocSessionContext);
}

export function useWordDocSession(): WordDocSession | null {
  return useContext(WordDocSessionContext)?.session ?? null;
}
