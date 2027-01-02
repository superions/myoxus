// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { TextDocMarkupViewMode } from "@myoxus/core/modules/text-doc/api";
import type { TextDocSession } from "@virgultum/content/text-doc";
import { createElement, Fragment, type ReactNode } from "react";

import type { TextDocActiveHeaderFooterBand } from "../section-sheet";

import { TextDocInsertFieldsGroup } from "./fields";
import { TextDocInsertImageGroup } from "./image";
import { TextDocInsertNotesGroup } from "./notes";
import { TextDocInsertObjectsGroup } from "./objects";
import { TextDocInsertTableGroup } from "./table";

export interface TextDocInsertGroupProps {
  readonly session: TextDocSession;
  readonly activeStoryId: string;
  readonly activeSectionIndex: number;
  readonly readonly: boolean;
  readonly markupMode?: TextDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onActivateStory?: (storyId: string) => void;
  readonly onActivateBand?: (
    band: TextDocActiveHeaderFooterBand,
    storyId?: string,
  ) => void;
  readonly onRequestRefresh?: () => void;
}

export {
  TextDocInsertFieldsGroup,
  TextDocInsertImageGroup,
  TextDocInsertNotesGroup,
  TextDocInsertObjectsGroup,
  TextDocInsertTableGroup,
};

/**
 * Compose all five pre-wired Wave 3 Insert Ribbon groups disjointly so Wave 3
 * tracks replace only their own file in `insert-groups/` without touching this
 * barrel or `ribbon.tsx`.
 */
export function renderTextDocInsertGroups(
  props: TextDocInsertGroupProps,
): ReactNode {
  return createElement(
    Fragment,
    null,
    createElement(TextDocInsertTableGroup, props),
    createElement(TextDocInsertImageGroup, props),
    createElement(TextDocInsertNotesGroup, props),
    createElement(TextDocInsertFieldsGroup, props),
    createElement(TextDocInsertObjectsGroup, props),
  );
}
