// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useCreatePresentation } from "./use-create-presentation";
import { useCreateWordDoc } from "./use-create-word-doc";
import { useCreateWorkbook } from "./use-create-workbook";
import { TemplateListMenuContentScrollable } from "@myoxus/core/modules/template-doc/view/template-list-menu";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import {
  DiagramIcon,
  EdgelessIcon,
  FileTextIcon,
  PageIcon,
  PlusIcon,
  PresentationIcon,
  TableIcon,
} from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import type { ComponentProps, MouseEvent } from "react";

type TemplateMenuProps = ComponentProps<
  typeof TemplateListMenuContentScrollable
>;
type CreateCallback = (
  ev?: MouseEvent,
) => boolean | void | Promise<boolean | void>;
type TemplateCallback = (
  id: string,
) => boolean | void | Promise<boolean | void>;

export type PageListNewPageMenuItemsProps = {
  disabled?: boolean;
  onCreateEdgeless: CreateCallback;
  onCreateFromTemplate?: TemplateCallback;
  onCreatePage: CreateCallback;
  workbookContext?: string;
  onWorkbookCreated?: (id: string) => void;
  templateCategoryFilter?: TemplateMenuProps["categoryFilter"];
  templateSuggestionInput?: TemplateMenuProps["suggestionInput"];
  templateSuggestionSurface?: TemplateMenuProps["suggestionSurface"];
};

/**
 * Context-scoped document creation submenu mounted inside `/all`, `/collection`,
 * and `/tag` header overflow menus (`ExplorerDisplayMenu` `leadingItems`),
 * preserving collection/tag scoping without cluttering view headers.
 */
export function PageListNewPageMenuItems({
  disabled,
  onCreateEdgeless,
  onCreateFromTemplate,
  onCreatePage,
  workbookContext,
  onWorkbookCreated,
  templateCategoryFilter: categoryFilter,
  templateSuggestionInput: suggestionInput,
  templateSuggestionSurface: suggestionSurface,
}: PageListNewPageMenuItemsProps) {
  const i18n = useI18n();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const workbook = useCreateWorkbook(
    undefined,
    workbookContext,
    onWorkbookCreated,
  );
  const wordDoc = useCreateWordDoc(undefined, onWorkbookCreated);
  const presentation = useCreatePresentation({
    onCreated: onWorkbookCreated,
  });
  const busy = Boolean(
    disabled || workbook.pending || wordDoc.pending || presentation.pending,
  );
  const invoke =
    <P extends unknown[]>(
      fn: (...args: P) => boolean | void | Promise<boolean | void>,
      mode?: "edgeless" | "page",
    ) =>
    async (...args: P) => {
      if ((await fn(...args)) === false) return;
      track.allDocs.header.actions.createDoc(mode ? { mode } : undefined);
    };
  const onPage = invoke(onCreatePage, "page");
  const modes = [
    [
      "page",
      "com.myoxus.new.page-mode",
      "com.myoxus.write_with_a_blank_page",
      PageIcon,
      onPage,
      "new-page-button-in-all-page",
      false,
    ],
    ...(wordDoc.create
      ? [
          [
            "word-doc",
            "com.myoxus.word-doc.new",
            "com.myoxus.word-doc.new-description",
            FileTextIcon,
            invoke(wordDoc.create),
            "new-word-doc-button-in-all-page",
            wordDoc.offline,
          ] as const,
        ]
      : []),
    ...(workbook.create
      ? [
          [
            "workbook",
            "com.myoxus.workbook.new",
            "com.myoxus.workbook.new-description",
            TableIcon,
            invoke(workbook.create),
            "new-workbook-button-in-all-page",
            false,
          ] as const,
        ]
      : []),
    ...(presentation.create
      ? [
          [
            "presentation",
            "com.myoxus.presentation.new",
            "com.myoxus.presentation.new-description",
            PresentationIcon,
            invoke(presentation.create),
            "new-presentation-button-in-all-page",
            false,
          ] as const,
        ]
      : []),
    ...(workbench
      ? [
          [
            "diagram",
            "com.myoxus.diagrams.catalog.new-title",
            "com.myoxus.diagrams.new-description",
            DiagramIcon,
            invoke((ev?: MouseEvent) => {
              workbench.open("/diagrams", { at: inferOpenMode(ev) });
              return true;
            }),
            "new-diagram-button-in-all-page",
            false,
          ] as const,
        ]
      : []),
    [
      "edgeless",
      "com.myoxus.new_edgeless",
      "com.myoxus.draw_with_a_blank_whiteboard",
      EdgelessIcon,
      invoke(onCreateEdgeless, "edgeless"),
      "new-edgeless-button-in-all-page",
      false,
    ],
  ] as const;

  return (
    <UI.MenuSub
      narrowBehavior="inline"
      subContentOptions={{ panelPadding: "comfortable", panelWidth: "wide" }}
      triggerOptions={{
        "aria-busy": busy || undefined,
        "data-testid": "explorer-new-page-menu-trigger",
        disabled: busy,
        prefixIcon: <PlusIcon />,
      }}
      items={
        <UI.MenuPanel data-testid="new-page-menu">
          {modes.map(([mode, title, desc, Icon, run, testId, itemDisabled]) => (
            <UI.MenuItem
              key={mode}
              data-testid={testId}
              disabled={busy || itemDisabled}
              onAuxClick={run}
              onClick={run}
              suffixIcon={<Icon />}
            >
              <UI.Stack gap="2xs">
                <UI.MyoxusText component="span">{i18n[title]()}</UI.MyoxusText>
                <UI.MyoxusText component="span" tone="secondary">
                  {i18n[desc]()}
                </UI.MyoxusText>
              </UI.Stack>
            </UI.MenuItem>
          ))}
          {onCreateFromTemplate && suggestionSurface ? (
            <>
              <UI.MenuSeparator />
              <TemplateListMenuContentScrollable
                categoryFilter={categoryFilter}
                disabled={busy}
                onSelect={invoke(onCreateFromTemplate)}
                suggestionInput={suggestionInput}
                suggestionSurface={suggestionSurface}
              />
            </>
          ) : null}
        </UI.MenuPanel>
      }
    >
      {i18n["New Page"]()}
    </UI.MenuSub>
  );
}
