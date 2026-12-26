// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useCreatePresentation } from "@myoxus/core/components/page-list/use-create-presentation";
import { useCreateWorkbook } from "@myoxus/core/components/page-list/use-create-workbook";
import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { usePageHelper } from "@myoxus/core/editor/virgultum/page-list/utils";
import { EditorSettingService } from "@myoxus/core/modules/editor-setting";
import {
  type TemplateCategoryFilter,
  TemplateDocService,
  TemplateSuggestionSurface,
} from "@myoxus/core/modules/template-doc";
import {
  TemplateListMenuAdd,
  TemplateListMenuContentScrollable,
} from "@myoxus/core/modules/template-doc/view/template-list-menu";
import { useTemplateApplicationAction } from "@myoxus/core/modules/template-doc/view/use-template-application";
import {
  WorkbenchLink,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import {
  ChevronDownIcon,
  DiagramIcon,
  EdgelessIcon,
  PageIcon,
  PresentationIcon,
  TableIcon,
  PlusIcon,
  SidebarIcon,
  TemplateIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import { ShellBrandWordmark } from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import {
  type ButtonHTMLAttributes,
  type CSSProperties,
  type ElementType,
  forwardRef,
  type HTMLAttributes,
  type MouseEvent,
  type PropsWithChildren,
  type ReactElement,
  type ReactNode,
  type SVGAttributes,
  useCallback,
  useMemo,
} from "react";
import type { To } from "react-router";

import { allowedSplitViewEntityTypes } from "../../workbench/view/split-view/types";
import { AppSidebarService } from "../sidebar-state";

export type History = {
  current: number;
  stack: string[];
};

export interface MenuItemProps extends HTMLAttributes<HTMLElement> {
  actionsInteractive?: boolean;
  active?: boolean;
  childrenOffset?: number | string;
  collapsed?: boolean;
  component?: ElementType;
  defaultOpened?: boolean;
  disabled?: boolean;
  href?: string;
  icon?: ReactElement<SVGAttributes<SVGElement>>;
  nestedChildren?: ReactNode;
  onCollapsedChange?: (collapsed: boolean) => void;
  onOpenedChange?: (opened: boolean) => void;
  opened?: boolean;
  postfix?: ReactElement;
  to?: To;
  tone?: "default" | "danger";
  type?: ButtonHTMLAttributes<HTMLButtonElement>["type"];
  [key: `data-${string}`]: unknown;
}

export interface MenuLinkItemProps extends MenuItemProps {
  linkComponent?: ElementType;
  to: To;
}

export interface AddPageButtonProps {
  className?: string;
  style?: CSSProperties;
}

const EXCLUDE_ONBOARDING_FILTER: TemplateCategoryFilter = {
  exclude: ["onboarding"],
};

const SIDEBAR_HOTKEY = ["$mod", "/"];
const RESIZE_SHORTCUT_CLS = "myoxus-app-sidebar-resize-shortcut";

function SidebarResizeTooltip() {
  const copy = useI18n();
  return (
    <UI.Stack gap="2xs">
      <UI.MyoxusText typographySlot="caption">
        {copy["com.myoxus.rootAppSidebar.resize-handle.tooltip.drag"]()}
      </UI.MyoxusText>
      <UI.MyoxusText typographySlot="caption">
        {copy["com.myoxus.rootAppSidebar.resize-handle.tooltip.click"]()}
      </UI.MyoxusText>
    </UI.Stack>
  );
}

function SidebarNavFrame({
  children,
  testId,
}: PropsWithChildren<{ testId?: string }>) {
  const copy = useI18n();
  const frameAttrs = {
    "aria-label": copy["com.myoxus.cmdk.category.navigation"](),
    c: "var(--myoxus-text-primary-color)",
    component: "nav" as const,
    "data-myoxus-ui-role": "app-sidebar",
    "data-testid": testId,
    gap: 0,
    h: "100%",
    pos: "relative" as const,
    w: "100%",
  };
  return <UI.Stack {...frameAttrs}>{children}</UI.Stack>;
}

/** Resizable, collapsible left navigation frame wired to AppSidebarService. */
export function AppSidebar({
  children,
  header,
}: PropsWithChildren<{ header?: ReactNode }>) {
  const state = useService(AppSidebarService).sidebar;
  const workbench = useService(WorkbenchService).workbench;

  const expanded = useLiveData(state.open$);
  const panelWidth = useLiveData(state.width$);
  const dragging = useLiveData(state.resizing$);

  const dropOptionsFactory = useMemo(
    () => () => ({
      canDrop: (feedback: UI.DropTargetGetFeedback<MyoxusDNDData>) => {
        const kind = feedback.source.data.entity?.type;
        return Boolean(
          (kind && allowedSplitViewEntityTypes.has(kind)) ||
          feedback.source.data.from?.at === "workbench:link",
        );
      },
      data: () => {
        const primaryView = workbench.views$.value[0];
        return primaryView
          ? {
              at: "workbench:resize-handle",
              edge: "left",
              viewId: primaryView.id,
            }
          : {};
      },
    }),
    [workbench],
  );

  const narrowDrawerEnabled =
    !BUILD_CONFIG.isElectron && !BUILD_CONFIG.isMobileEdition;

  return (
    <UI.ResponsiveSidePanel
      data-myoxus-ui-role="app-sidebar-shell"
      data-testid="app-sidebar-wrapper"
      desktopResize={{
        onResizing: (active) => state.setResizing(active),
        onWidthChange: (next) => state.setWidth(next),
        resizeHandleDropTargetOptions: dropOptionsFactory,
        resizeHandlePos: "right",
        resizeHandleTooltip: <SidebarResizeTooltip />,
        resizeHandleTooltipOptions: { align: "center", side: "right" },
        resizeHandleTooltipShortcut: SIDEBAR_HOTKEY,
        resizeHandleTooltipShortcutClassName: RESIZE_SHORTCUT_CLS,
        resizing: dragging,
        width: panelWidth,
      }}
      drawerOnNarrow={narrowDrawerEnabled}
      onOpenChange={(next) => state.setOpen(next)}
      opened={expanded}
      side="left"
      surface="navigation"
    >
      <SidebarNavFrame testId="app-sidebar">
        {!BUILD_CONFIG.isElectron ? header : null}
        <UI.Box
          data-myoxus-ui-role="app-sidebar-container"
          data-testid="sliderBar-inner"
          display="flex"
          flex="1 1 auto"
          mih={0}
        >
          {children}
        </UI.Box>
      </SidebarNavFrame>
    </UI.ResponsiveSidePanel>
  );
}

function SidebarSkeletonShell({ keepOpen }: { keepOpen?: boolean }) {
  const state = useServiceOptional(AppSidebarService)?.sidebar;
  const openValue = useLiveData(state?.open$);
  const widthValue = useLiveData(state?.width$);

  return (
    <UI.ResponsiveSidePanel
      data-myoxus-ui-role="app-sidebar-shell"
      drawerOnNarrow={!BUILD_CONFIG.isElectron && !BUILD_CONFIG.isMobileEdition}
      onOpenChange={(next) => state?.setOpen(next)}
      opened={Boolean(keepOpen || openValue || !state)}
      side="left"
      style={{ width: widthValue }}
      surface="navigation"
    >
      <SidebarNavFrame>
        {!BUILD_CONFIG.isElectron ? (
          <UI.SidebarHeaderControls data-myoxus-ui-role="app-sidebar-fallback-header">
            <UI.SidebarHeaderMainSlot>
              <ShellBrandWordmark
                alt="Myoxus"
                data-myoxus-ui-role="app-sidebar-brand-logo"
              />
            </UI.SidebarHeaderMainSlot>
          </UI.SidebarHeaderControls>
        ) : null}
        <UI.Box
          aria-busy="true"
          data-myoxus-ui-role="app-sidebar-fallback-body"
          flex="1 1 auto"
          mih={0}
        />
      </SidebarNavFrame>
    </UI.ResponsiveSidePanel>
  );
}

export function AppSidebarFallback() {
  return <SidebarSkeletonShell />;
}

export function ShellAppSidebarFallback() {
  return <SidebarSkeletonShell keepOpen />;
}

/** Header button toggling the left navigation sidebar open or collapsed. */
export const AppSidebarToggle = () => {
  const copy = useI18n();
  const state = useService(AppSidebarService).sidebar;
  const expanded = useLiveData(state.open$);

  const onPress = useCallback(() => {
    track.$.navigationPanel.$.toggle({
      type: expanded ? "collapse" : "expand",
    });
    state.toggleSidebar();
  }, [expanded, state]);

  return (
    <UI.ShellSidebarToggle
      aria-label={
        expanded
          ? copy["com.myoxus.sidebarSwitch.collapse"]()
          : copy["com.myoxus.sidebarSwitch.expand"]()
      }
      aria-expanded={expanded}
      collapsed={!expanded}
      data-myoxus-ui-role="button:icon-only:app-sidebar-collapse"
      data-testid="app-sidebar-collapse-button"
      onClick={onPress}
    >
      <SidebarIcon data-myoxus-ui-role="app-sidebar-collapse-icon" />
    </UI.ShellSidebarToggle>
  );
};

/** Sidebar row bridging collapsible section headers and flat navigation rows. */
export const MenuItem = forwardRef<HTMLElement, MenuItemProps>(
  function SidebarRow(props, ref) {
    const {
      actionsInteractive,
      active,
      children,
      className,
      collapsed,
      disabled,
      icon,
      onClick,
      onCollapsedChange,
      postfix,
      "data-myoxus-ui-role": customRole,
      ...rest
    } = props;
    const isSection = onCollapsedChange !== undefined;
    const roleName =
      typeof customRole === "string"
        ? customRole
        : isSection
          ? "sidebar-section-row"
          : "sidebar-row";

    const shared = {
      ...rest,
      actions: postfix,
      actionsInteractive,
      active,
      className,
      "data-myoxus-ui-role": roleName,
      disabled,
      onClick,
    };

    return isSection ? (
      <UI.SidebarSectionHeader
        ref={ref}
        {...shared}
        collapsed={collapsed}
        data-collapsible="true"
        label={children}
        leading={icon}
        onCollapsedChange={onCollapsedChange}
      />
    ) : (
      <UI.SidebarNavItem
        ref={ref}
        {...shared}
        data-collapsible={false}
        icon={icon}
      >
        {children}
      </UI.SidebarNavItem>
    );
  },
);

/** Router-linked sidebar navigation row defaulting to WorkbenchLink. */
export const MenuLinkItem = forwardRef<HTMLElement, MenuLinkItemProps>(
  function SidebarLinkRow({ linkComponent = WorkbenchLink, to, ...rest }, ref) {
    return <MenuItem ref={ref} {...rest} component={linkComponent} to={to} />;
  },
);

/** Primary sidebar creation action supporting direct creation or mode/template menu. */
export function AddPageButton(props: AddPageButtonProps) {
  const copy = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const templates = useService(TemplateDocService);
  const workbench = useService(WorkbenchService).workbench;
  const editorSettings = useService(EditorSettingService);
  const regionalPreferences = useRegionalPreferences();
  const templateAction = useTemplateApplicationAction("sidebar");
  const workbook = useCreateWorkbook();
  const presentation = useCreatePresentation();
  const pageHelper = usePageHelper(workspace.docCollection);

  const defaultMode = useLiveData(
    editorSettings.editorSetting.settings$.selector((s) => s.newDocDefaultMode),
  );
  const pageTemplateEnabled = useLiveData(
    templates.setting.enablePageTemplate$,
  );
  const pageTemplateId = useLiveData(templates.setting.pageTemplateDocId$);

  const createDocument = useCallback(
    async (event?: MouseEvent, requestedMode?: DocMode) => {
      const target = inferOpenMode(event);
      if (pageTemplateEnabled && pageTemplateId) {
        const applied = await templateAction.apply(pageTemplateId, {
          creationContext: {},
          date: new Date(),
          regionalPreferences,
        });
        if (!applied.ok) return false;
        workbench.openDoc(applied.docId, { at: target });
        return true;
      }
      pageHelper.createPage(requestedMode, { at: target });
      return true;
    },
    [
      pageHelper,
      pageTemplateEnabled,
      pageTemplateId,
      regionalPreferences,
      templateAction,
      workbench,
    ],
  );

  const onDirectCreate = useAsyncCallback(
    async (event?: MouseEvent) => {
      if (!(await createDocument(event))) return;
      track.$.navigationPanel.$.createDoc();
    },
    [createDocument],
  );

  const onModeCreate = useAsyncCallback(
    async (mode: DocMode, event?: MouseEvent) => {
      if (!(await createDocument(event, mode))) return;
      track.$.navigationPanel.$.createDoc();
      track.$.sidebar.newDoc.quickStart({ with: mode });
    },
    [createDocument],
  );

  const onTemplateSelect = useAsyncCallback(
    async (templateId: string) => {
      const applied = await templateAction.apply(templateId, {
        creationContext: {},
        date: new Date(),
        regionalPreferences,
      });
      if (!applied.ok) return;
      workbench.openDoc(applied.docId);
      track.$.sidebar.newDoc.quickStart({ with: "template" });
    },
    [regionalPreferences, templateAction, workbench],
  );

  const assignTriggerRef = useCallback(
    (node: HTMLElement | null) => {
      templateAction.triggerRef.current = node;
    },
    [templateAction.triggerRef],
  );

  const busy =
    templateAction.pending || workbook.pending || presentation.pending;

  const menuItems = (
    <>
      <UI.MenuItem
        data-testid="sidebar-new-menu-page"
        disabled={busy}
        onAuxClick={(event) => void onModeCreate("page", event)}
        onClick={(event) => void onModeCreate("page", event)}
        prefixIcon={<PageIcon />}
      >
        {copy["Page"]()}
      </UI.MenuItem>
      {workbook.create && (
        <UI.MenuItem
          data-testid="sidebar-new-menu-workbook"
          prefixIcon={<TableIcon />}
          disabled={busy}
          onClick={workbook.create}
          onAuxClick={workbook.create}
        >
          {copy["com.myoxus.workbook.noun"]()}
        </UI.MenuItem>
      )}
      {presentation.create && (
        <UI.MenuItem
          data-testid="sidebar-new-menu-presentation"
          prefixIcon={<PresentationIcon />}
          disabled={busy}
          onClick={presentation.create}
          onAuxClick={presentation.create}
        >
          {copy["com.myoxus.sidebar.frame.presentation"]()}
        </UI.MenuItem>
      )}
      <UI.MenuItem
        data-testid="sidebar-new-menu-diagram"
        prefixIcon={<DiagramIcon />}
        disabled={busy}
        onClick={(event) => {
          workbench.open("/diagrams", { at: inferOpenMode(event) });
        }}
        onAuxClick={(event) => {
          workbench.open("/diagrams", { at: inferOpenMode(event) });
        }}
      >
        {copy["com.myoxus.diagrams.noun"]()}
      </UI.MenuItem>
      <UI.MenuItem
        data-testid="sidebar-new-menu-edgeless"
        disabled={busy}
        onAuxClick={(event) => void onModeCreate("edgeless", event)}
        onClick={(event) => void onModeCreate("edgeless", event)}
        prefixIcon={<EdgelessIcon />}
      >
        {copy["Edgeless"]()}
      </UI.MenuItem>
      <UI.MenuSeparator />
      <UI.MenuSub
        items={
          <TemplateListMenuContentScrollable
            categoryFilter={EXCLUDE_ONBOARDING_FILTER}
            disabled={busy}
            onSelect={onTemplateSelect}
            suffixItems={
              <>
                <UI.MenuSeparator />
                <TemplateListMenuAdd />
              </>
            }
            suggestionSurface={TemplateSuggestionSurface.SidebarNewPage}
          />
        }
        subContentOptions={{ panelWidth: "display" }}
        triggerOptions={{ prefixIcon: <TemplateIcon /> }}
      >
        {copy["Template"]()}
      </UI.MenuSub>
    </>
  );

  if (defaultMode !== "ask") {
    return (
      <UI.SplitMenuButton
        ref={assignTriggerRef}
        aria-busy={busy}
        actionIcon={<PlusIcon />}
        actionTestId="sidebar-new-page-button"
        className={props.className}
        data-myoxus-ui-role="button:sidebar-new-page"
        disabled={busy}
        fluid
        label={copy["New Page"]()}
        menuAriaLabel={copy["com.myoxus.common.open-menu"]()}
        menuContentOptions={{
          align: "start",
          panelWidth: "display",
          side: "bottom",
        }}
        menuItems={menuItems}
        menuTestId="sidebar-new-page-menu-trigger"
        onActionAuxClick={onDirectCreate}
        onClick={onDirectCreate}
        style={props.style}
        variant="sidebar"
      />
    );
  }

  return (
    <UI.Menu
      contentOptions={{ align: "start", panelWidth: "display", side: "bottom" }}
      items={menuItems}
    >
      <UI.Button
        ref={assignTriggerRef}
        aria-busy={busy}
        aria-label={busy ? copy["Loading"]() : undefined}
        block
        className={props.className}
        data-myoxus-ui-role="button:sidebar-new-page-menu"
        data-testid="sidebar-new-page-with-ask-button"
        disabled={busy}
        justifyContent="flex-start"
        prefix={<PlusIcon />}
        style={props.style}
        suffix={<ChevronDownIcon aria-hidden />}
        variant="sidebar"
      >
        {copy["New Page"]()}
      </UI.Button>
    </UI.Menu>
  );
}
