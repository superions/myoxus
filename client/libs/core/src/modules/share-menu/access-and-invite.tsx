// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useSharingUrl } from "@myoxus/core/components/hooks/myoxus/use-share-url";
import { WorkspaceMemberPicker } from "@myoxus/core/components/member-selector";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { EditorService } from "@myoxus/core/modules/editor";
import {
  DocGrantedUsersService,
  type GrantedUser,
  type Member,
} from "@myoxus/core/modules/permissions";
import { ShareInfoService } from "@myoxus/core/modules/share-doc";
import type { WorkspaceMetadata } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { DocRole, WorkspaceMemberStatus } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  EdgelessIcon,
  InformationIcon,
  LinkIcon,
  PageIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import track from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import { useCallback, useEffect, useMemo, useState } from "react";

type ShareCopy = ReturnType<typeof useI18n>;

const ASSIGNABLE_ROLES: readonly DocRole[] = [
  DocRole.Manager,
  DocRole.Editor,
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
  [DocRole.Reader]: "com.myoxus.share-menu.option.permission.can-read",
  [DocRole.Commenter]: "com.myoxus.share-menu.option.permission.can-read",
  [DocRole.None]: "com.myoxus.share-menu.option.permission.no-access",
};

function formatRoleLabel(copy: ShareCopy, role: DocRole): string {
  const key =
    ROLE_COPY_KEY[role] ?? "com.myoxus.share-menu.option.permission.no-access";
  const fn = copy[key];
  return typeof fn === "function" ? (fn as () => string)() : role;
}

function isAssignableRole(value: string | null): value is DocRole {
  return Boolean(value && ASSIGNABLE_ROLES.includes(value as DocRole));
}

function isWorkspaceDefaultRole(value: string | null): value is DocRole {
  return Boolean(value && WORKSPACE_DEFAULT_ROLES.includes(value as DocRole));
}

/** Private document link copy split-button supporting default, page, and edgeless modes. */
export function PrivateLinkCopyFooter({
  docId,
  workspaceId,
}: {
  workspaceId: string;
  docId: string;
}) {
  const copy = useI18n();
  const activeEditor = useService(EditorService).editor;
  const activeMode = useLiveData(activeEditor.mode$);
  const sharing = useSharingUrl({ pageId: docId, workspaceId });

  const copyDefaultUrl = useCallback(() => {
    sharing.onClickCopyLink(activeMode);
  }, [activeMode, sharing]);

  return (
    <UI.SplitMenuButton
      actionIcon={<LinkIcon />}
      actionTestId="share-menu-copy-link-button"
      label={copy["com.myoxus.share-menu.copy"]()}
      menuAriaLabel={copy["com.myoxus.common.open-menu"]()}
      menuItems={
        <UI.MenuPanel>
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
        </UI.MenuPanel>
      }
      onClick={copyDefaultUrl}
      variant="primary"
    />
  );
}

/** Inline collaborator invite composer built on WorkspaceMemberPicker. */
export function ShareCollaboratorInvite({
  disabled,
  excludedUserIds,
}: {
  disabled?: boolean;
  excludedUserIds: readonly string[];
}) {
  const copy = useI18n();
  const grantedUsersService = useService(DocGrantedUsersService);
  const [pickedMembers, setPickedMembers] = useState<Member[]>([]);
  const [chosenRole, setChosenRole] = useState<DocRole>(DocRole.Reader);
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
      await grantedUsersService.grantUsersRole(targetUserIds, chosenRole);
      grantedUsersService.reset();
      grantedUsersService.loadMore();
      setPickedMembers([]);
      UI.notify.success({
        title: copy["com.myoxus.share-menu.member-management.update-success"](),
      });
    } catch (cause) {
      const err = UserFriendlyError.fromAny(cause);
      UI.notify.error({ message: err.message, title: err.name });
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
  record,
}: {
  record: GrantedUser;
  allowManage: boolean;
  allowTransfer: boolean;
}) {
  const copy = useI18n();
  const grantedUsersService = useService(DocGrantedUsersService);
  const { openConfirmModal } = UI.useConfirmModal();
  const [mutating, setMutating] = useState(false);

  const applyRoleUpdate = useAsyncCallback(
    async (nextRole: DocRole) => {
      if (mutating || nextRole === record.role) return;
      setMutating(true);
      try {
        await grantedUsersService.updateUserRole(record.user.id, nextRole);
        track.$.sharePanel.$.modifyUserDocRole({
          control: "member list",
          role: nextRole,
        });
      } catch (cause) {
        const err = UserFriendlyError.fromAny(cause);
        UI.notify.error({ message: err.message, title: err.name });
      } finally {
        setMutating(false);
      }
    },
    [grantedUsersService, mutating, record.role, record.user.id],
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
      track.$.sharePanel.$.modifyUserDocRole({
        control: "member list",
        role: "remove",
      });
    } catch (cause) {
      const err = UserFriendlyError.fromAny(cause);
      UI.notify.error({ message: err.message, title: err.name });
    } finally {
      setMutating(false);
    }
  }, [grantedUsersService, mutating, record.user.id]);

  const personLabel =
    record.user.name || record.user.email || copy["Unknown User"]();
  const canEditEntry = allowManage && record.role !== DocRole.Owner;

  return (
    <UI.MenuDetailRow data-myoxus-ui-role="share-menu-managed-member-row">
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
      {canEditEntry ? (
        <UI.Menu
          items={
            <UI.MenuPanel>
              {ASSIGNABLE_ROLES.map((role) => (
                <UI.MenuItem
                  key={role}
                  checked={record.role === role}
                  disabled={mutating}
                  onSelect={() => applyRoleUpdate(role)}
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
                    {copy[
                      "com.myoxus.share-menu.member-management.set-as-owner"
                    ]()}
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
            </UI.MenuPanel>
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
      )}
    </UI.MenuDetailRow>
  );
}

/** Tab 1 body: inline member invitation, workspace default access, collaborators, and link copy. */
export function AccessAndInviteTab({
  currentPage,
  workspaceMetadata,
}: {
  workspaceMetadata: WorkspaceMetadata;
  currentPage: Store;
}) {
  const copy = useI18n();
  const shareInfoService = useService(ShareInfoService);
  const grantedUsersService = useService(DocGrantedUsersService);
  const dialogService = useService(WorkspaceDialogService);

  const allowManageUsers = Boolean(
    useGuard("Doc_Users_Manage", currentPage.id),
  );
  const allowTransferOwner = Boolean(
    useGuard("Doc_TransferOwner", currentPage.id),
  );
  const isWorkspaceAdmin = Boolean(useGuard("Workspace_Administrators_Manage"));

  const shareInfo = useLiveData(shareInfoService.shareInfo.info$);
  const shareError = useLiveData(shareInfoService.shareInfo.error$);
  const collaborators = useLiveData(grantedUsersService.grantedUsers$);
  const loadingCollaborators = useLiveData(grantedUsersService.isLoading$);
  const collaboratorsError = useLiveData(grantedUsersService.error$);
  const hasMoreCollaborators = useLiveData(grantedUsersService.hasMore$);
  const totalCollaborators = useLiveData(grantedUsersService.grantedUserCount$);

  useEffect(() => {
    shareInfoService.shareInfo.revalidate();
    grantedUsersService.reset();
    grantedUsersService.loadMore();
  }, [currentPage.id, grantedUsersService, shareInfoService]);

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
      if (!isWorkspaceDefaultRole(candidate)) return;
      setSavingDefaultRole(true);
      try {
        await grantedUsersService.updateDocDefaultRole(candidate);
        shareInfoService.shareInfo.revalidate();
        track.$.sharePanel.$.modifyDocDefaultRole({ role: candidate });
      } catch (cause) {
        const err = UserFriendlyError.fromAny(cause);
        UI.notify.error({ message: err.message, title: err.name });
      } finally {
        setSavingDefaultRole(false);
      }
    },
    [grantedUsersService, shareInfoService],
  );

  const existingCollaboratorIds = useMemo(
    () => collaborators.map((entry) => entry.user.id),
    [collaborators],
  );

  if (shareError && shareInfo === null) {
    return (
      <UI.Stack gap="sm">
        <UI.Alert
          color="myoxusError"
          title={copy["com.myoxus.common.operation-failed"]()}
        >
          <UI.Button
            onClick={() => shareInfoService.shareInfo.revalidate()}
            variant="secondary"
          >
            {copy["Retry"]()}
          </UI.Button>
        </UI.Alert>
        <UI.Divider />
        <PrivateLinkCopyFooter
          docId={currentPage.id}
          workspaceId={workspaceMetadata.id}
        />
      </UI.Stack>
    );
  }

  if (shareInfo === null) {
    return (
      <UI.Stack gap="sm">
        <UI.Skeleton height={36} />
        <UI.Skeleton height={64} />
        <UI.Skeleton height={36} />
      </UI.Stack>
    );
  }

  const activeDefaultRole = shareInfo?.defaultRole ?? DocRole.None;
  const collaboratorHeading = copy[
    "com.myoxus.share-menu.member-management.header"
  ]({
    memberCount: String(totalCollaborators),
  });

  return (
    <UI.Stack data-myoxus-ui-role="share-menu-page" gap="md">
      {allowManageUsers ? (
        <ShareCollaboratorInvite excludedUserIds={existingCollaboratorIds} />
      ) : null}

      <UI.MenuSection>
        <UI.MenuSectionLabel>
          {copy["com.myoxus.share-menu.generalAccess"]()}
        </UI.MenuSectionLabel>
        <UI.MenuDetailRow>
          <UI.Group gap="xs" wrap="nowrap">
            <UI.MyoxusText typographySlot="body-small">
              {copy["com.myoxus.share-menu.option.permission.label"]()}
            </UI.MyoxusText>
            <UI.Tooltip
              content={copy["com.myoxus.share-menu.option.permission.tips"]()}
            >
              <InformationIcon />
            </UI.Tooltip>
          </UI.Group>
          {allowManageUsers ? (
            <UI.Select
              allowDeselect={false}
              aria-label={copy[
                "com.myoxus.share-menu.option.permission.label"
              ]()}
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
          )}
        </UI.MenuDetailRow>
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
            <UI.Skeleton height={32} />
            <UI.Skeleton height={32} />
          </UI.Stack>
        ) : (
          <UI.MenuScrollableSection>
            <UI.Stack gap="xs">
              {collaborators.map((entry) => (
                <CollaboratorAccessRow
                  key={entry.user.id}
                  allowManage={allowManageUsers}
                  allowTransfer={allowTransferOwner && isWorkspaceAdmin}
                  record={entry}
                />
              ))}
              {hasMoreCollaborators ? (
                <UI.Group justify="center" pt="xs">
                  <UI.Button
                    loading={loadingCollaborators}
                    onClick={() => grantedUsersService.loadMore()}
                    variant="secondary"
                  >
                    {copy[
                      "com.myoxus.history.confirm-restore-modal.load-more"
                    ]()}
                  </UI.Button>
                </UI.Group>
              ) : null}
            </UI.Stack>
          </UI.MenuScrollableSection>
        )}
      </UI.MenuSection>

      <UI.Divider />
      <PrivateLinkCopyFooter
        docId={currentPage.id}
        workspaceId={workspaceMetadata.id}
      />
    </UI.Stack>
  );
}
