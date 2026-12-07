// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard/use-guard";
import { useDocumentOperations } from "@myoxus/core/components/hooks/myoxus/use-document-operations";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import {
  AppSidebar,
  MenuItem,
  MenuLinkItem,
  UpdaterButton,
} from "@myoxus/core/modules/app-sidebar/views";
import {
  GlobalDialogService,
  WorkspaceDialogService,
} from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { AudioMediaManagerService } from "@myoxus/core/modules/media";
import type { AudioAttachmentBlock } from "@myoxus/core/modules/media/entities/audio-attachment-block";
import { AudioAttachmentService } from "@myoxus/core/modules/media/services/audio-attachment";
import { GuardService } from "@myoxus/core/modules/permissions";
import { CMDKQuickSearchService } from "@myoxus/core/modules/quicksearch";
import { AuthService, DefaultServerService } from "@myoxus/core/modules/server";
import { GlobalState } from "@myoxus/core/modules/storage";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import {
  canUseLocalWorkspaces,
  type WorkspaceMetadata,
  WorkspaceService,
} from "@myoxus/core/modules/workspace";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import { UserFriendlyError } from "@myoxus/error";
import { ServerFeature } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { CollaborationIcon, TrashIcon } from "@myoxus/icons/react";
import {
  LiveData,
  useFramework,
  useLiveData,
  useService,
  useServices,
} from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  SidebarNavFooter,
  SidebarNavList,
  SidebarNavPinned,
  SidebarNavRoot,
  SidebarNavSection,
  SidebarNavSectionDivider,
} from "@myoxus/ui-facade";
import {
  memo,
  type MouseEvent,
  type ReactElement,
  type RefObject,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";
import { combineLatest, debounceTime, map, of } from "rxjs";

import { useSeekTime } from "../hooks/use-seek-time";
import { StructureTreeOrganizeTree } from "../structure-tree";
import { FavoritesSidebarSection } from "./favorites-section";
import { LibrarySection } from "./library-section";
import {
  PrimaryNavigation,
  WorkspaceViewsNavigation,
} from "./primary-navigation";
import { UserInfo } from "./sidebar-utilities";
import { TagExplorerSidebarSection } from "./tag-explorer-section";
import { WorkspaceMenu } from "./workspace-menu";
import { WorkspaceSidebarHeader } from "./workspace-sidebar-header";

export type SidebarAccordionSectionId =
  "favorites" | "library" | "folders" | "tag-explorer";

export const SIDEBAR_ACTIVE_SECTION_KEY = "sidebar:section:active";

const VALID_SIDEBAR_ACCORDION_SECTIONS: ReadonlySet<string> = new Set<string>([
  "favorites",
  "library",
  "folders",
  "tag-explorer",
]);

/**
 * Resolves the persisted active accordion section for the left sidebar.
 * Defaults to `"folders"` when unset; `"none"` represents all sections closed.
 */
export function parseSidebarAccordionSection(
  stored: unknown,
): SidebarAccordionSectionId | null {
  if (stored === "none" || stored === null) return null;
  if (
    typeof stored === "string" &&
    VALID_SIDEBAR_ACCORDION_SECTIONS.has(stored)
  ) {
    return stored as SidebarAccordionSectionId;
  }
  return "folders";
}

function runSmoothTransition(step: () => void) {
  if (document.startViewTransition) {
    document.startViewTransition(() => {
      step();
    });
    return;
  }
  step();
}

/** Workspace menu shortcut opening the members tab when authorized. */
export function InviteMembersButton({
  onBeforeOpen,
}: {
  onBeforeOpen?: () => void;
}) {
  const copy = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const dialogs = useService(WorkspaceDialogService);
  const canManage = useGuard("Workspace_Users_Manage");

  const openMembers = useCallback(() => {
    onBeforeOpen?.();
    dialogs.open("workspace-settings", { activeTab: "workspace:members" });
  }, [dialogs, onBeforeOpen]);

  if (workspace.flavour === "local" || !canManage) {
    return null;
  }

  return (
    <MenuItem
      data-testid="slider-bar-invite-members-button"
      icon={<CollaborationIcon />}
      onClick={openMembers}
    >
      {copy["Invite Members"]()}
    </MenuItem>
  );
}

/** Footer link to the workspace trash view that also accepts dragged documents. */
export function TrashButton() {
  const copy = useI18n();
  const docs = useService(DocsService);
  const guards = useService(GuardService);
  const globalContext = useService(GlobalContextService).globalContext;
  const trashActive = useLiveData(globalContext.isTrash.$);
  const { moveManyToTrash } = useDocumentOperations();
  const { openConfirmModal } = UI.useConfirmModal();

  const { dropTargetRef, draggedOver } = UI.useDropTarget<MyoxusDNDData>(
    () => ({
      allowExternal: true,
      canDrop: (feedback) => feedback.source.data.entity?.type === "doc",
      data: { at: "app-sidebar:trash" },
      onDrop: (feedback) => {
        const entity = feedback.source.data.entity;
        if (entity?.type !== "doc") return;

        const picked =
          feedback.source.data.selection?.type === "doc"
            ? feedback.source.data.selection.ids
            : [entity.id];
        const records = [...new Set(picked)]
          .filter(Boolean)
          .map((id) => docs.list.doc$(id).value)
          .filter((rec) => rec !== undefined);

        if (records.length === 0) return;

        const multi = records.length > 1;
        const count = String(records.length);

        openConfirmModal({
          confirmButtonOptions: { variant: "error" },
          confirmText: copy["Delete"](),
          description: multi
            ? copy["com.myoxus.moveToTrash.confirmModal.description.multiple"]({
                number: count,
              })
            : copy["com.myoxus.moveToTrash.confirmModal.description"]({
                title: records[0].title$.value || copy["Untitled"](),
              }),
          onConfirm: async () => {
            try {
              for (const rec of records) {
                if (!(await guards.can("Doc_Trash", rec.id))) {
                  UI.notify({ title: copy["com.myoxus.no-permission"]() });
                  return;
                }
              }
              await moveManyToTrash(records);
            } catch (err) {
              console.error(err);
              const friendly = UserFriendlyError.fromAny(err);
              UI.notify({
                title: copy.t(
                  `error.${friendly.name}`,
                  friendly.message,
                  friendly.data,
                ),
              });
            }
          },
          title: multi
            ? copy["com.myoxus.moveToTrash.confirmModal.title.multiple"]({
                number: count,
              })
            : copy["com.myoxus.moveToTrash.confirmModal.title"](),
        });
      },
    }),
    [copy, docs.list, guards, moveManyToTrash, openConfirmModal],
  );

  return (
    <MenuLinkItem
      ref={dropTargetRef}
      active={trashActive || draggedOver}
      icon={<TrashIcon />}
      to="/trash"
      tone="danger"
    >
      <span data-testid="trash-page">
        {copy["com.myoxus.workspaceSubPath.trash"]()}
      </span>
    </MenuLinkItem>
  );
}

/** Docked sidebar mini-player shown while an audio attachment plays off-screen. */
export function SidebarAudioPlayer() {
  const manager = useService(AudioMediaManagerService);
  const attachments = useService(AudioAttachmentService);
  const playback = useLiveData(manager.playbackState$);
  const stats = useLiveData(manager.playbackStats$);
  const [block, setBlock] = useState<AudioAttachmentBlock | null>(null);

  useEffect(() => {
    if (!stats?.key) {
      setBlock(null);
      return;
    }
    const ref = attachments.get(stats.key);
    if (!ref) {
      setBlock(null);
      return;
    }
    setBlock(ref.obj);
    return () => ref.release();
  }, [attachments, stats?.key]);

  const sameTab = BUILD_CONFIG.isElectron
    ? stats?.tabId === manager.currentTabId
    : true;

  const visible$ = useMemo(
    () =>
      LiveData.from(
        combineLatest([
          block?.rendering$ ?? of(false),
          manager.playbackState$,
        ]).pipe(
          map(
            ([inlineVisible, state]) =>
              Boolean(state && state.state !== "stopped") &&
              !(sameTab && inlineVisible),
          ),
          debounceTime(50),
        ),
        false,
      ),
    [block, manager.playbackState$, sameTab],
  );
  const visible = useLiveData(visible$);
  const position = useSeekTime(playback, stats?.duration);

  const stopBubble =
    <E extends MouseEvent>(fn: () => void) =>
    (event: E) => {
      event.stopPropagation();
      fn();
    };

  if (!visible || !playback || !stats) {
    return null;
  }

  return (
    <UI.MiniAudioPlayer
      duration={stats.duration}
      name={stats.name}
      onClick={stopBubble(() =>
        manager.focusAudioMedia(stats.key, stats.tabId),
      )}
      onPause={stopBubble(() => manager.pause())}
      onPlay={stopBubble(() => manager.play())}
      onPlaybackRateChange={(rate) => manager.setPlaybackRate(rate)}
      onSeek={(time) => manager.seekTo(time)}
      onStop={stopBubble(() => manager.stop())}
      playbackRate={playback.playbackRate || 1}
      playbackState={playback.state}
      seekTime={position}
      waveform={stats.waveform}
    />
  );
}

/** Root desktop navigation sidebar composing header, workspace switcher, primary nav, tree, and footer. */
export const RootAppSidebar = memo(
  function WorkspaceNavigationSidebar(): ReactElement {
    const { authService, cMDKQuickSearchService, workbenchService } =
      useServices({
        AuthService,
        CMDKQuickSearchService,
        WorkbenchService,
      });
    const authStatus = useLiveData(authService.session.status$);
    const workspaceDialogs = useService(WorkspaceDialogService);
    const globalDialogs = useService(GlobalDialogService);
    const defaultServer = useService(DefaultServerService).server;
    const workbench = workbenchService.workbench;
    const { jumpToPage } = useNavigateHelper();
    const framework = useFramework();
    const globalState = useMemo(
      () => framework.getOptional(GlobalState) ?? null,
      [framework],
    );
    const [activeSection, setActiveSection] =
      useState<SidebarAccordionSectionId | null>(() =>
        parseSidebarAccordionSection(
          globalState?.get<string>(SIDEBAR_ACTIVE_SECTION_KEY),
        ),
      );

    useEffect(() => {
      if (!globalState) return;
      const subscription = globalState
        .watch<string>(SIDEBAR_ACTIVE_SECTION_KEY)
        .subscribe((value) => {
          setActiveSection(parseSidebarAccordionSection(value));
        });
      return () => subscription.unsubscribe();
    }, [globalState]);

    const toggleAccordionSection = useCallback(
      (section: SidebarAccordionSectionId) => {
        const next = activeSection === section ? null : section;
        setActiveSection(next);
        globalState?.set(SIDEBAR_ACTIVE_SECTION_KEY, next ?? "none");
      },
      [activeSection, globalState],
    );

    const setAccordionSectionExpanded = useCallback(
      (section: SidebarAccordionSectionId, expanded: boolean) => {
        const next = expanded
          ? section
          : activeSection === section
            ? null
            : activeSection;
        setActiveSection(next);
        globalState?.set(SIDEBAR_ACTIVE_SECTION_KEY, next ?? "none");
      },
      [activeSection, globalState],
    );

    const openSearch = useCallback(
      () => cMDKQuickSearchService.toggle(),
      [cMDKQuickSearchService],
    );

    const switchWorkspace = useCallback(
      (workspaceMetadata: WorkspaceMetadata) => {
        runSmoothTransition(() => {
          for (const view of workbench.views$.value) {
            if (view !== workbench.activeView$.value) {
              workbench.close(view);
            }
          }
          jumpToPage(workspaceMetadata.id, "home");
        });
      },
      [jumpToPage, workbench],
    );

    const openPreferences = useCallback(() => {
      workspaceDialogs.open("workspace-settings", {
        activeTab: "workspace:preference",
      });
      track.$.navigationPanel.$.openSettings();
    }, [workspaceDialogs]);

    const startCreateWorkspace = useCallback(
      (returnFocusRef: RefObject<HTMLElement | null>) => {
        const localEnabled =
          canUseLocalWorkspaces() &&
          (BUILD_CONFIG.isNative ||
            defaultServer.config$.value.features.includes(
              ServerFeature.LocalWorkspace,
            ));

        if (authStatus !== "authenticated" && !localEnabled) {
          globalDialogs.open("sign-in", {});
          return;
        }

        track.$.navigationPanel.workspaceList.createWorkspace();
        globalDialogs.open(
          "create-workspace",
          { returnFocusRef },
          (created) => {
            if (created) {
              jumpToPage(created.metadata.id, created.defaultDocId ?? "home");
            }
          },
        );
      },
      [authStatus, defaultServer, globalDialogs, jumpToPage],
    );

    const startImportWorkspace = useCallback(() => {
      track.$.navigationPanel.workspaceList.createWorkspace({
        control: "import",
      });
      globalDialogs.open("import-workspace", undefined, (imported) => {
        if (imported) jumpToPage(imported.workspace.id, "home");
      });
    }, [globalDialogs, jumpToPage]);

    const headerSlot = (
      <WorkspaceSidebarHeader
        onSearch={openSearch}
        showNotifications={authStatus === "authenticated"}
      />
    );

    const pinnedRegion = (
      <SidebarNavPinned>
        <SidebarNavSection data-myoxus-ui-role="sidebar-workspace-section">
          <WorkspaceMenu
            onAddWorkspace={startImportWorkspace}
            onNewWorkspace={startCreateWorkspace}
            onOpenWorkspaceSettings={openPreferences}
            onSelectWorkspace={switchWorkspace}
          />
          <SidebarNavSectionDivider />
          <PrimaryNavigation />
        </SidebarNavSection>
      </SidebarNavPinned>
    );

    const navigationRegion = (
      <SidebarNavList scrollBehavior="section">
        <WorkspaceViewsNavigation />
        <FavoritesSidebarSection
          expanded={activeSection === "favorites"}
          onToggle={() => toggleAccordionSection("favorites")}
        />
        <LibrarySection
          expanded={activeSection === "library"}
          onToggle={() => toggleAccordionSection("library")}
        />
        <SidebarNavSection
          data-myoxus-ui-role="sidebar-folder-section"
          scrollable={activeSection === "folders"}
        >
          <StructureTreeOrganizeTree
            chrome="folders"
            expanded={activeSection === "folders"}
            onExpandedChange={(expanded) =>
              setAccordionSectionExpanded("folders", expanded)
            }
          />
        </SidebarNavSection>
        <TagExplorerSidebarSection
          expanded={activeSection === "tag-explorer"}
          onToggle={() => toggleAccordionSection("tag-explorer")}
        />
      </SidebarNavList>
    );

    const footerRegion = (
      <SidebarNavFooter>
        <SidebarNavSection>
          <TrashButton />
          <SidebarNavSectionDivider />
        </SidebarNavSection>
        <UserInfo />
        <SidebarAudioPlayer />
        {BUILD_CONFIG.isElectron ? <UpdaterButton /> : null}
      </SidebarNavFooter>
    );

    return (
      <AppSidebar header={headerSlot}>
        <SidebarNavRoot>
          {pinnedRegion}
          {navigationRegion}
          {footerRegion}
        </SidebarNavRoot>
      </AppSidebar>
    );
  },
);
