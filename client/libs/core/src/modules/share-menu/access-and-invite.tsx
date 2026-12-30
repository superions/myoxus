// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useSharingUrl } from "@myoxus/core/components/hooks/myoxus/use-share-url";
import { WorkspaceMemberPicker } from "@myoxus/core/components/member-selector";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { EditorService } from "@myoxus/core/modules/editor";
import {
  type DocGrantedUsersController,
  type GrantedUser,
  type Member,
  useDocGrantedUsers,
  WorkspacePermissionService,
} from "@myoxus/core/modules/permissions";
import { useShareInfo } from "@myoxus/core/modules/share-doc";
import type { WorkspaceMetadata } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { DocRole, WorkspaceMemberStatus } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  BlockIcon,
  EdgelessIcon,
  InformationIcon,
  LinkIcon,
  PageIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import track from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import {
  forwardRef,
  type HTMLAttributes,
  type PropsWithChildren,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";
import { Virtuoso } from "react-virtuoso";

import { PublicLinkAccessSection } from "./public-and-export";

type ShareCopy = ReturnType<typeof useI18n>;

const ASSIGNABLE_ROLES: readonly DocRole[] = [
  DocRole.Manager,
  DocRole.Editor,
  DocRole.Commenter,
  DocRole.Reader,
];

const WORKSPACE_DEFAULT_ROLES: readonly DocRole[] = [
  DocRole.Manager,
  DocRole.Editor,
  DocRole.Reader,
  DocRole.None,
];

const ROLE_COPY_KEY: Partial<Record<DocRole, keyof ShareCopy>> = {
  [DocRole.Owner]: "Owner",
  [DocRole.Manager]: "com.myoxus.share-menu.option.permission.can-manage",
  [DocRole.Editor]: "com.myoxus.share-menu.option.permission.can-edit",
  [DocRole.Commenter]: "com.myoxus.share-menu.option.permission.can-comment",
  [DocRole.Reader]: "com.myoxus.share-menu.option.permission.can-read",
  [DocRole.None]: "com.myoxus.share-menu.option.permission.no-access",
};

const EMPTY_GRANTED_USERS: GrantedUser[] = [];

const SHARE_MENU_VIRTUAL_LIST_HEIGHT =
  "min(calc(calc(var(--mantine-spacing-xl) + var(--mantine-spacing-xs) + var(--mantine-spacing-2xs)) * 8 + var(--mantine-spacing-xl)), calc(calc(var(--mantine-spacing-2xl) + var(--mantine-spacing-sm)) * 13))";

const ShareMenuVirtualScroller = forwardRef<
  HTMLDivElement,
  PropsWithChildren<HTMLAttributes<HTMLDivElement>>
>(({ children, style, ...props }, ref) => (
  <UI.Scrollable.Root>
    <UI.Scrollable.VirtualizedViewport
      {...props}
      ref={ref}
      style={{
        ...style,
        height: SHARE_MENU_VIRTUAL_LIST_HEIGHT,
        maxHeight: SHARE_MENU_VIRTUAL_LIST_HEIGHT,
        minHeight: SHARE_MENU_VIRTUAL_LIST_HEIGHT,
      }}
    >
      {children}
    </UI.Scrollable.VirtualizedViewport>
    <UI.Scrollable.Scrollbar />
  </UI.Scrollable.Root>
));

ShareMenuVirtualScroller.displayName = "ShareMenuVirtualScroller";

function formatRoleLabel(copy: ShareCopy, role: DocRole): string {
  const key =
    ROLE_COPY_KEY[role] ?? "com.myoxus.share-menu.option.permission.no-access";
  const fn = copy[key];
  return typeof fn === "function" ? (fn as () => string)() : role;
}

function formatLocalizedError(copy: ShareCopy, cause: unknown): string {
  const err = UserFriendlyError.fromAny(cause);
  return copy.t(`error.${err.name}`, err.message, err.data);
}

function isAssignableRole(value: string | null): value is DocRole {
  return Boolean(value && ASSIGNABLE_ROLES.includes(value as DocRole));
}

function isWorkspaceDefaultRole(value: string | null): value is DocRole {
  return Boolean(value && WORKSPACE_DEFAULT_ROLES.includes(value as DocRole));
}

/** Private document link copy split-button supporting default, page, edgeless, and selected block modes. */
export function PrivateLinkCopyFooter({
  allowModeLinks = true,
  docId,
  secondary,
  workspaceId,
}: {
  allowModeLinks?: boolean;
  workspaceId: string;
  docId: string;
  secondary?: boolean;
}) {
  const copy = useI18n();
  const activeEditor = useServiceOptional(EditorService)?.editor;
  const activeMode = useLiveData(activeEditor?.mode$);
  const editorContainer = useLiveData(activeEditor?.editorContainer$);
  const { ref: containerRef, width: containerWidth } =
    UI.useResponsiveElementSize<HTMLDivElement>();
  const showDesktopShortcut =
    BUILD_CONFIG.isDesktopEdition &&
    (containerWidth === 0 || containerWidth > 320);

  const [selected, setSelected] = useState<{
    blockIds: string[];
    elementIds: string[];
  }>({ blockIds: [], elementIds: [] });

  useEffect(() => {
    if (!allowModeLinks || !activeEditor) {
      setSelected({ blockIds: [], elementIds: [] });
      return;
    }
    let active = true;
    const host = editorContainer?.host;
    if (host) {
      void import("@myoxus/core/components/hooks/myoxus/selected-host-nodes")
        .then(({ getSelectedNodes }) => {
          if (active) {
            setSelected(getSelectedNodes(host, activeMode));
          }
        })
        .catch(console.error);
    } else {
      setSelected({
        blockIds: activeEditor.selectedPageBlocks(),
        elementIds: [],
      });
    }
    return () => {
      active = false;
    };
  }, [activeEditor, activeMode, allowModeLinks, editorContainer]);

  const sharing = useSharingUrl({ pageId: docId, workspaceId });

  // Standard Copy Link intentionally omits mode so recipients open the document's default view.
  const copyDefaultUrl = useCallback(() => {
    sharing.onClickCopyLink();
  }, [sharing]);

  const copySelectedBlockUrl = useCallback(() => {
    sharing.onClickCopyLink(activeMode, selected.blockIds, selected.elementIds);
  }, [activeMode, selected.blockIds, selected.elementIds, sharing]);

  const hasSelectedNodes =
    selected.blockIds.length + selected.elementIds.length > 0;

  if (!allowModeLinks) {
    return (
      <UI.Button
        block
        data-testid="share-menu-copy-link-button"
        onClick={copyDefaultUrl}
        prefix={<LinkIcon />}
        variant={secondary ? "secondary" : "primary"}
      >
        {copy["com.myoxus.share-menu.copy"]()}
      </UI.Button>
    );
  }

  return (
    <UI.SplitMenuButton
      ref={containerRef}
      actionIcon={<LinkIcon />}
      actionTestId="share-menu-copy-link-button"
      label={copy["com.myoxus.share-menu.copy"]()}
      menuAriaLabel={copy["com.myoxus.common.open-menu"]()}
      menuItems={
        <>
          <UI.MenuItem
            data-testid="share-link-menu-copy-page"
            onSelect={() => sharing.onClickCopyLink("page")}
            prefixIcon={<PageIcon />}
          >
            {copy["com.myoxus.share-menu.copy.page"]()}
          </UI.MenuItem>
          <UI.MenuItem
            data-testid="share-link-menu-copy-edgeless"
            onSelect={() => sharing.onClickCopyLink("edgeless")}
            prefixIcon={<EdgelessIcon />}
          >
            {copy["com.myoxus.share-menu.copy.edgeless"]()}
          </UI.MenuItem>
          <UI.MenuItem
            data-testid="share-link-menu-copy-block"
            disabled={!hasSelectedNodes}
            onSelect={copySelectedBlockUrl}
            prefixIcon={<BlockIcon />}
          >
            {copy["com.myoxus.share-menu.copy.block"]()}
          </UI.MenuItem>
        </>
      }
      onClick={copyDefaultUrl}
      shortcut={
        showDesktopShortcut
          ? environment.isMacOs
            ? "⌘ + ⌥ + C"
            : "Ctrl + Shift + C"
          : undefined
      }
      spacing={secondary ? "section" : "none"}
      variant={secondary ? "secondary" : "primary"}
    />
  );
}

/** Inline collaborator invite composer built on WorkspaceMemberPicker. */
export function ShareCollaboratorInvite({
  disabled,
  docId,
  excludedUserIds,
  grantedUsersService: grantedUsersProp,
}: {
  disabled?: boolean;
  docId?: string;
  excludedUserIds: readonly string[];
  grantedUsersService?: DocGrantedUsersController;
}) {
  const copy = useI18n();
  const fallbackGrantedUsers = useDocGrantedUsers(docId ?? "");
  const grantedUsersService =
    grantedUsersProp ?? fallbackGrantedUsers ?? undefined;
  const [pickedMembers, setPickedMembers] = useState<Member[]>([]);
  const [chosenRole, setChosenRole] = useState<DocRole>(DocRole.Manager);
  const [sending, setSending] = useState(false);

  const roleChoices = useMemo(
    () =>
      ASSIGNABLE_ROLES.map((role) => ({
        label: formatRoleLabel(copy, role),
        value: role,
      })),
    [copy],
  );

  const submitInvite = useAsyncCallback(async () => {
    if (pickedMembers.length === 0 || sending) return;
    setSending(true);
    try {
      const targetUserIds = pickedMembers.map((member) => member.id);
      track.$.sharePanel.$.inviteUserDocRole({
        control: "member list",
        role: chosenRole,
      });
      if (!grantedUsersService) return;
      await grantedUsersService.grantUsersRole(targetUserIds, chosenRole);
      grantedUsersService.reset();
      grantedUsersService.loadMore();
      setPickedMembers([]);
      UI.notify.success({
        title: copy["Invitation sent"](),
      });
    } catch (cause) {
      UI.notify.error({
        title: formatLocalizedError(copy, cause),
      });
    } finally {
      setSending(false);
    }
  }, [chosenRole, copy, grantedUsersService, pickedMembers, sending]);

  const onlyAcceptedMembers = useCallback(
    (candidate: Member) => candidate.status === WorkspaceMemberStatus.Accepted,
    [],
  );

  return (
    <UI.Stack data-myoxus-ui-role="share-menu-invite-section" gap="xs">
      <UI.Group align="flex-start" gap="xs" wrap="nowrap">
        <UI.Box flex={1} miw={0}>
          <WorkspaceMemberPicker
            data-myoxus-ui-role="share-menu-invite-picker"
            disabled={disabled || sending}
            emptyText={copy["com.myoxus.share-menu.invite-editor.no-found"]()}
            excludeIds={excludedUserIds}
            filterMember={onlyAcceptedMembers}
            onChange={setPickedMembers}
            placeholder={copy[
              "com.myoxus.share-menu.invite-editor.placeholder"
            ]()}
            selectedMembers={pickedMembers}
          />
        </UI.Box>
        <UI.Select
          allowDeselect={false}
          aria-label={copy["com.myoxus.share-menu.option.permission.label"]()}
          contentSized
          data={roleChoices}
          disabled={disabled || sending}
          onChange={(next) => {
            if (isAssignableRole(next)) setChosenRole(next);
          }}
          value={chosenRole}
        />
        <UI.Button
          disabled={disabled || pickedMembers.length === 0 || sending}
          loading={sending}
          onClick={submitInvite}
          size="large"
          variant="primary"
        >
          {copy["com.myoxus.share-menu.invite-editor.invite"]()}
        </UI.Button>
      </UI.Group>
    </UI.Stack>
  );
}

function CollaboratorAccessRow({
  allowManage,
  allowTransfer,
  grantedUsersService,
  record,
}: {
  record: GrantedUser;
  allowManage: boolean;
  allowTransfer: boolean;
  grantedUsersService: DocGrantedUsersController;
}) {
  const copy = useI18n();
  const { openConfirmModal } = UI.useConfirmModal();
  const [mutating, setMutating] = useState(false);

  const applyRoleUpdate = useAsyncCallback(
    async (nextRole: DocRole) => {
      if (mutating || nextRole === record.role) return;
      setMutating(true);
      try {
        const updated = await grantedUsersService.updateUserRole(
          record.user.id,
          nextRole,
        );
        track.$.sharePanel.$.modifyUserDocRole({
          control: "member list",
          role: nextRole,
        });
        if (updated) {
          UI.notify.success({
            title:
              copy["com.myoxus.share-menu.member-management.update-success"](),
          });
        } else {
          UI.notify.error({
            title:
              copy["com.myoxus.share-menu.member-management.update-fail"](),
          });
        }
      } catch (cause) {
        UI.notify.error({
          title: formatLocalizedError(copy, cause),
        });
      } finally {
        setMutating(false);
      }
    },
    [copy, grantedUsersService, mutating, record.role, record.user.id],
  );

  const requestOwnershipTransfer = useCallback(() => {
    openConfirmModal({
      cancelText: copy["Cancel"](),
      confirmButtonOptions: { variant: "primary" },
      confirmText: copy["Confirm"](),
      description:
        copy[
          "com.myoxus.share-menu.member-management.set-as-owner.confirm.description"
        ](),
      onConfirm: () => applyRoleUpdate(DocRole.Owner),
      title:
        copy[
          "com.myoxus.share-menu.member-management.set-as-owner.confirm.title"
        ](),
    });
  }, [applyRoleUpdate, copy, openConfirmModal]);

  const revokeAccess = useAsyncCallback(async () => {
    if (mutating) return;
    setMutating(true);
    try {
      await grantedUsersService.revokeUsersRole(record.user.id);
      grantedUsersService.loadMore();
      track.$.sharePanel.$.modifyUserDocRole({
        control: "member list",
        role: "remove",
      });
    } catch (cause) {
      UI.notify.error({
        title: formatLocalizedError(copy, cause),
      });
    } finally {
      setMutating(false);
    }
  }, [copy, grantedUsersService, mutating, record.user.id]);

  const personLabel =
    record.user.name || record.user.email || copy["Unknown User"]();
  const canEditEntry = allowManage && record.role !== DocRole.Owner;

  const roleControl = canEditEntry ? (
    <UI.Menu
      contentOptions={{ align: "end" }}
      items={
        <>
          {ASSIGNABLE_ROLES.map((role) => (
            <UI.MenuItem
              key={role}
              disabled={mutating}
              onSelect={() => applyRoleUpdate(role)}
              selected={record.role === role}
            >
              {formatRoleLabel(copy, role)}
            </UI.MenuItem>
          ))}
          {allowTransfer ? (
            <>
              <UI.MenuSeparator />
              <UI.MenuItem
                disabled={mutating}
                onSelect={requestOwnershipTransfer}
              >
                {copy["com.myoxus.share-menu.member-management.set-as-owner"]()}
              </UI.MenuItem>
            </>
          ) : null}
          <UI.MenuSeparator />
          <UI.MenuItem
            disabled={mutating}
            onSelect={revokeAccess}
            type="danger"
          >
            {copy["com.myoxus.share-menu.member-management.remove"]()}
          </UI.MenuItem>
        </>
      }
    >
      <UI.MenuTrigger disabled={mutating} variant="plain">
        {formatRoleLabel(copy, record.role)}
      </UI.MenuTrigger>
    </UI.Menu>
  ) : (
    <UI.MenuInlineText tone="secondary">
      {formatRoleLabel(copy, record.role)}
    </UI.MenuInlineText>
  );

  return (
    <UI.MenuDetailRow
      data-myoxus-ui-role="share-menu-managed-member-row"
      justify="start"
      right={roleControl}
    >
      <UI.Group gap="xs" miw={0} wrap="nowrap">
        <UI.Avatar
          name={personLabel}
          size="sm"
          url={record.user.avatarUrl ?? undefined}
        />
        <UI.SurfaceListItemMain grow>
          <UI.SurfaceListText kind="title">{personLabel}</UI.SurfaceListText>
          {record.user.email ? (
            <UI.SurfaceListText kind="description">
              {record.user.email}
            </UI.SurfaceListText>
          ) : null}
        </UI.SurfaceListItemMain>
      </UI.Group>
    </UI.MenuDetailRow>
  );
}

/** Tab 1 body: inline member invitation, workspace + public general access, collaborators, and link copy. */
export function AccessAndInviteTab({
  allowEdgeless = true,
  allowModeLinks = true,
  currentPage,
  docId,
  workspaceMetadata,
}: {
  allowEdgeless?: boolean;
  allowModeLinks?: boolean;
  workspaceMetadata: WorkspaceMetadata;
  currentPage?: Store;
  docId?: string;
}) {
  const copy = useI18n();
  const targetDocId = docId ?? currentPage?.id ?? "";
  const shareInfoEntity = useShareInfo(targetDocId);
  const grantedUsersService = useDocGrantedUsers(targetDocId);
  const dialogService = useService(WorkspaceDialogService);
  const workspacePermissionService = useService(WorkspacePermissionService);

  const allowManageUsers = Boolean(useGuard("Doc_Users_Manage", targetDocId));
  const allowTransferOwner = Boolean(
    useGuard("Doc_TransferOwner", targetDocId),
  );
  const isWorkspaceOwner = Boolean(
    useLiveData(workspacePermissionService.permission.isOwner$),
  );
  const canTransferOwner = allowTransferOwner && isWorkspaceOwner;

  const shareInfo = useLiveData(shareInfoEntity?.info$);
  const shareError = useLiveData(shareInfoEntity?.error$);
  const collaborators =
    useLiveData(grantedUsersService?.grantedUsers$) ?? EMPTY_GRANTED_USERS;
  const loadingCollaborators =
    useLiveData(grantedUsersService?.isLoading$) ?? false;
  const collaboratorsError = useLiveData(grantedUsersService?.error$);
  const totalCollaborators =
    useLiveData(grantedUsersService?.grantedUserCount$) ?? 0;

  useEffect(() => {
    shareInfoEntity?.revalidate();
  }, [shareInfoEntity, targetDocId]);

  useEffect(() => {
    if (!grantedUsersService) return;
    grantedUsersService.reset();
    grantedUsersService.loadMore();
  }, [grantedUsersService, targetDocId]);

  const [savingDefaultRole, setSavingDefaultRole] = useState(false);
  const defaultRoleChoices = useMemo(
    () =>
      WORKSPACE_DEFAULT_ROLES.map((role) => ({
        label: formatRoleLabel(copy, role),
        value: role,
      })),
    [copy],
  );

  const updateWorkspaceDefaultRole = useAsyncCallback(
    async (candidate: string | null) => {
      if (!isWorkspaceDefaultRole(candidate) || !grantedUsersService) return;
      setSavingDefaultRole(true);
      try {
        await grantedUsersService.updateDocDefaultRole(candidate);
        shareInfoEntity?.revalidate();
        track.$.sharePanel.$.modifyDocDefaultRole({ role: candidate });
      } catch (cause) {
        UI.notify.error({
          title: formatLocalizedError(copy, cause),
        });
      } finally {
        setSavingDefaultRole(false);
      }
    },
    [copy, grantedUsersService, shareInfoEntity],
  );

  const loadMoreCollaborators = useCallback(() => {
    grantedUsersService?.loadMore();
  }, [grantedUsersService]);

  const renderVirtualCollaborator = useCallback(
    (_index: number, entry: GrantedUser) =>
      grantedUsersService ? (
        <CollaboratorAccessRow
          key={entry.user.id}
          allowManage={allowManageUsers}
          allowTransfer={canTransferOwner}
          grantedUsersService={grantedUsersService}
          record={entry}
        />
      ) : null,
    [allowManageUsers, canTransferOwner, grantedUsersService],
  );

  const existingCollaboratorIds = useMemo(
    () => collaborators.map((entry) => entry.user.id),
    [collaborators],
  );

  if (shareError && (shareInfo === null || shareInfo === undefined)) {
    return (
      <UI.Stack gap="sm">
        <UI.Alert
          color="myoxusError"
          title={copy["com.myoxus.common.operation-failed"]()}
        >
          <UI.Button
            onClick={() => shareInfoEntity?.revalidate()}
            variant="secondary"
          >
            {copy["Retry"]()}
          </UI.Button>
        </UI.Alert>
        <UI.Divider />
        <PrivateLinkCopyFooter
          allowModeLinks={allowModeLinks}
          docId={targetDocId}
          workspaceId={workspaceMetadata.id}
        />
      </UI.Stack>
    );
  }

  if (shareInfo === null || shareInfo === undefined) {
    return (
      <UI.Stack gap="sm">
        <UI.Skeleton height="2.25rem" />
        <UI.Skeleton height="4rem" />
        <UI.Skeleton height="2.25rem" />
      </UI.Stack>
    );
  }

  const activeDefaultRole = shareInfo?.defaultRole ?? DocRole.None;
  const showDefaultRoleTips =
    activeDefaultRole === DocRole.Reader ||
    activeDefaultRole === DocRole.Editor ||
    activeDefaultRole === DocRole.None;
  const collaboratorHeading = copy[
    "com.myoxus.share-menu.member-management.header"
  ]({
    memberCount: String(totalCollaborators),
  });

  const workspaceDefaultControl = allowManageUsers ? (
    <UI.Select
      allowDeselect={false}
      aria-label={copy["com.myoxus.share-menu.option.permission.label"]()}
      contentSized
      data={defaultRoleChoices}
      disabled={savingDefaultRole}
      onChange={(next) => void updateWorkspaceDefaultRole(next)}
      value={activeDefaultRole}
    />
  ) : (
    <UI.MenuInlineText tone="secondary">
      {formatRoleLabel(copy, activeDefaultRole)}
    </UI.MenuInlineText>
  );

  return (
    <UI.Stack data-myoxus-ui-role="share-menu-page" gap="md">
      {allowManageUsers ? (
        <ShareCollaboratorInvite
          docId={targetDocId}
          excludedUserIds={existingCollaboratorIds}
          grantedUsersService={grantedUsersService ?? undefined}
        />
      ) : null}

      <UI.MenuSection>
        <UI.MenuSectionLabel>
          {copy["com.myoxus.share-menu.generalAccess"]()}
        </UI.MenuSectionLabel>
        <UI.Stack gap="xs">
          <UI.MenuDetailRow right={workspaceDefaultControl}>
            <UI.Group gap="xs" wrap="nowrap">
              <UI.MyoxusText typographySlot="body-small">
                {copy["com.myoxus.share-menu.option.permission.label"]()}
              </UI.MyoxusText>
              {showDefaultRoleTips ? (
                <UI.Tooltip
                  content={copy[
                    "com.myoxus.share-menu.option.permission.tips"
                  ]()}
                >
                  <InformationIcon />
                </UI.Tooltip>
              ) : null}
            </UI.Group>
          </UI.MenuDetailRow>

          <PublicLinkAccessSection
            allowEdgeless={allowEdgeless}
            currentPage={currentPage}
            docId={targetDocId}
          />
        </UI.Stack>
      </UI.MenuSection>

      <UI.MenuSection data-myoxus-ui-role="share-menu-managed-members-list">
        <UI.Group align="center" justify="space-between" wrap="nowrap">
          <UI.MenuSectionLabel>{collaboratorHeading}</UI.MenuSectionLabel>
          {allowManageUsers ? (
            <UI.InlineActionButton
              onClick={() =>
                dialogService.open("workspace-settings", {
                  activeTab: "workspace:members",
                })
              }
            >
              {copy["com.myoxus.share-menu.invite-editor.manage-members"]()}
            </UI.InlineActionButton>
          ) : null}
        </UI.Group>
        {collaboratorsError ? (
          <UI.Alert
            color="myoxusError"
            title={copy["com.myoxus.common.operation-failed"]()}
          >
            <UI.Button
              onClick={() => {
                if (!grantedUsersService) return;
                grantedUsersService.reset();
                grantedUsersService.loadMore();
              }}
              variant="secondary"
            >
              {copy["Retry"]()}
            </UI.Button>
          </UI.Alert>
        ) : loadingCollaborators && collaborators.length === 0 ? (
          <UI.Stack gap="xs">
            <UI.Skeleton height="2rem" />
            <UI.Skeleton height="2rem" />
          </UI.Stack>
        ) : collaborators.length < 8 ? (
          <UI.MenuScrollableSection maxHeight="default">
            <UI.Stack gap="xs">
              {grantedUsersService
                ? collaborators.map((entry) => (
                    <CollaboratorAccessRow
                      key={entry.user.id}
                      allowManage={allowManageUsers}
                      allowTransfer={canTransferOwner}
                      grantedUsersService={grantedUsersService}
                      record={entry}
                    />
                  ))
                : null}
            </UI.Stack>
          </UI.MenuScrollableSection>
        ) : (
          <UI.Stack
            flex="1 1 auto"
            mah={SHARE_MENU_VIRTUAL_LIST_HEIGHT}
            mih={0}
          >
            <Virtuoso
              components={{ Scroller: ShareMenuVirtualScroller }}
              data={collaborators}
              endReached={loadMoreCollaborators}
              itemContent={renderVirtualCollaborator}
              totalCount={totalCollaborators}
            />
          </UI.Stack>
        )}
      </UI.MenuSection>

      <UI.Divider />
      <PrivateLinkCopyFooter
        allowModeLinks={allowModeLinks}
        docId={targetDocId}
        workspaceId={workspaceMetadata.id}
      />
    </UI.Stack>
  );
}
