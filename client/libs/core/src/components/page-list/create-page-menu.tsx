// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useCreatePresentation } from "./use-create-presentation";
import { useCreateWorkbook } from "./use-create-workbook";
import { TemplateListMenuContentScrollable } from "@myoxus/core/modules/template-doc/view/template-list-menu";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import {
  DiagramIcon,
  EdgelessIcon,
  PageIcon,
  PlusIcon,
  PresentationIcon,
  TableIcon,
} from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  type ComponentProps,
  type HTMLAttributes,
  type MouseEvent,
  type PropsWithChildren,
  useState,
} from "react";

type TemplateMenuProps = ComponentProps<
  typeof TemplateListMenuContentScrollable
>;
type CreateCallback = (
  ev?: MouseEvent,
) => boolean | void | Promise<boolean | void>;
type TemplateCallback = (
  id: string,
) => boolean | void | Promise<boolean | void>;

type DivBase = Omit<HTMLAttributes<HTMLDivElement>, "children" | "onClick">;
export type PageListNewPageButtonProps = DivBase & {
  disabled?: boolean;
  onCreateDoc: CreateCallback;
  onCreateEdgeless: CreateCallback;
  onCreateFromTemplate?: TemplateCallback;
  onCreatePage: CreateCallback;
  workbookContext?: string;
  onWorkbookCreated?: (id: string) => void;
  size?: "default" | "small";
  templateCategoryFilter?: TemplateMenuProps["categoryFilter"];
  templateSuggestionInput?: TemplateMenuProps["suggestionInput"];
  templateSuggestionSurface?: TemplateMenuProps["suggestionSurface"];
};

/** Split button for creating blank pages, whiteboards, workbooks or template-based documents. */
export function PageListNewPageButton(
  props: PropsWithChildren<PageListNewPageButtonProps>,
) {
  const {
    children,
    onCreateDoc,
    onCreateEdgeless,
    onCreateFromTemplate,
    onCreatePage,
    workbookContext,
    onWorkbookCreated,
    disabled,
    size: _ignoredSize,
    templateCategoryFilter: categoryFilter,
    templateSuggestionInput: suggestionInput,
    templateSuggestionSurface: suggestionSurface,
    ...wrapperProps
  } = props;
  const i18n = useI18n();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const workbook = useCreateWorkbook(
    undefined,
    workbookContext,
    onWorkbookCreated,
  );
  const presentation = useCreatePresentation({
    onCreated: onWorkbookCreated,
  });
  const busy = workbook.pending || presentation.pending;
  const [opened, setOpened] = useState(false);
  const invoke =
    <P extends unknown[]>(
      fn: (...args: P) => boolean | void | Promise<boolean | void>,
      mode?: "edgeless" | "page",
    ) =>
    async (...args: P) => {
      if ((await fn(...args)) === false) return;
      setOpened(false);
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
    ],
    ...(workbook.create
      ? [
          [
            "workbook",
            "com.myoxus.workbook.new",
            "com.myoxus.workbook.new-description",
            TableIcon,
            invoke(workbook.create),
            "new-workbook-button-in-all-page",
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
          ] as const,
        ]
      : []),
    ...(workbench
      ? [
          [
            "diagram",
            "com.myoxus.diagrams.catalog.new-title",
            "com.myoxus.diagrams.catalog.new-description",
            DiagramIcon,
            invoke((ev?: MouseEvent) => {
              workbench.open("/diagrams", { at: inferOpenMode(ev) });
              return true;
            }),
            "new-diagram-button-in-all-page",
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
    ],
  ] as const;
  return (
    <UI.SplitMenuButton
      {...wrapperProps}
      disabled={disabled || busy}
      aria-busy={busy || wrapperProps["aria-busy"]}
      actionIcon={<PlusIcon />}
      actionTestId="new-page-button-trigger"
      fluid={false}
      label={children}
      menuContentOptions={{
        align: "end",
        hideWhenDetached: true,
        onInteractOutside: () => setOpened(false),
        panelPadding: "comfortable",
      }}
      menuItems={
        <UI.MenuPanel data-testid="new-page-menu">
          {modes.map(([mode, title, desc, Icon, run, testId]) => (
            <UI.MenuItem
              key={mode}
              data-testid={testId}
              disabled={busy}
              closeMenuOnClick={false}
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
                onSelect={invoke(onCreateFromTemplate)}
                suggestionInput={suggestionInput}
                suggestionSurface={suggestionSurface}
              />
            </>
          ) : null}
        </UI.MenuPanel>
      }
      menuRootOptions={{ onOpenChange: setOpened, open: opened }}
      menuTestId="new-page-button-menu-trigger"
      onActionAuxClick={onPage}
      onClick={invoke(onCreateDoc)}
      variant="secondary"
    />
  );
}
