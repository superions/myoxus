// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocMarkupViewMode } from "@myoxus/core/modules/word-doc/api";
import type { WordDocSession } from "@virgultum/content/word-doc";
import { createElement, Fragment, type ReactNode } from "react";

import type { WordDocActiveHeaderFooterBand } from "../section-sheet";

import { WordDocInsertFieldsGroup } from "./fields";
import { WordDocInsertImageGroup } from "./image";
import { WordDocInsertNotesGroup } from "./notes";
import { WordDocInsertObjectsGroup } from "./objects";
import { WordDocInsertTableGroup } from "./table";

export interface WordDocInsertGroupProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly activeSectionIndex: number;
  readonly readonly: boolean;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onActivateStory?: (storyId: string) => void;
  readonly onActivateBand?: (
    band: WordDocActiveHeaderFooterBand,
    storyId?: string,
  ) => void;
  readonly onRequestRefresh?: () => void;
}

export {
  WordDocInsertFieldsGroup,
  WordDocInsertImageGroup,
  WordDocInsertNotesGroup,
  WordDocInsertObjectsGroup,
  WordDocInsertTableGroup,
};

/**
 * Compose all five pre-wired Wave 3 Insert Ribbon groups disjointly so Wave 3
 * tracks replace only their own file in `insert-groups/` without touching this
 * barrel or `ribbon.tsx`.
 */
export function renderWordDocInsertGroups(
  props: WordDocInsertGroupProps,
): ReactNode {
  return createElement(
    Fragment,
    null,
    createElement(WordDocInsertTableGroup, props),
    createElement(WordDocInsertImageGroup, props),
    createElement(WordDocInsertNotesGroup, props),
    createElement(WordDocInsertFieldsGroup, props),
    createElement(WordDocInsertObjectsGroup, props),
  );
}
