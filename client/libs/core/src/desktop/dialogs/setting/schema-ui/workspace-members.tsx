// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import {
  type Member,
  WorkspaceMembersService,
  WorkspacePermissionService,
} from "@myoxus/core/modules/permissions";
import { AuthService } from "@myoxus/core/modules/server";
import { WorkspaceShareSettingService } from "@myoxus/core/modules/share-setting";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { canUseLocalWorkspaces } from "@myoxus/core/modules/workspace/local-workspace-capability";
import { UserFriendlyError } from "@myoxus/error";
import {
  Permission,
  WorkspaceInviteLinkExpireTime,
  WorkspaceMemberStatus,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { MoreHorizontalIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Avatar,
  Badge,
  Button,
  ConfirmModal,
  FormSelect,
  Group,
  IconButton,
  Input,
  Menu,
  MenuItem,
  Modal,
  MyoxusText,
  notify,
  Pagination,
  SettingsControlEmpty,
  SettingsControlList,
  SettingsListItemMeta,
  SettingsListItemTitle,
  SettingsNotice,
  SettingsPage,
  SettingsSection,
  Skeleton,
  Stack,
  SurfaceListItem,
  SurfaceListItemMain,
  SurfaceListMeta,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  useForm,
} from "@myoxus/ui-facade";
import { useEffect, useState } from "react";

import { ExistingUserInviteDialog } from "../workspace-setting/members/existing-user-invite-dialog";
import { EnableCloudPanel } from "./workspace-preferences";

export interface InviteWorkspaceMemberModalProps {
  open: boolean;
  onClose: () => void;
}

const ASSIGNABLE_ROLES: readonly {
  readonly permission: Permission;
  readonly labelKey: "Admin" | "Collaborator" | "Commenter" | "Reader";
}[] = [
  { permission: Permission.Admin, labelKey: "Admin" },
  { permission: Permission.Collaborator, labelKey: "Collaborator" },
  { permission: Permission.Commenter, labelKey: "Commenter" },
  { permission: Permission.Reader, labelKey: "Reader" },
];

const LINK_EXPIRATIONS: readonly {
  readonly value: WorkspaceInviteLinkExpireTime;
  readonly days: string;
}[] = [
  { value: WorkspaceInviteLinkExpireTime.OneDay, days: "1" },
  { value: WorkspaceInviteLinkExpireTime.ThreeDays, days: "3" },
  { value: WorkspaceInviteLinkExpireTime.OneWeek, days: "7" },
  { value: WorkspaceInviteLinkExpireTime.OneMonth, days: "30" },
];

/** Loading skeleton fallback for the workspace members list. */
export const MemberListFallback = () => (
  <Stack gap="xs">
    <Skeleton height={44} />
    <Skeleton height={44} />
    <Skeleton height={44} />
  </Stack>
);

export const MembersPanelFallback = () => <MemberListFallback />;

/** Per-member role & lifecycle actions menu (approve, change role, remove). */
export function MemberOptions({
  member,
  isOwner,
  isAdmin,
  currentUserId,
}: {
  member: Member;
  isOwner: boolean;
  isAdmin: boolean;
  currentUserId?: string;
}) {
  const t = useI18n();
  const membersService = useService(WorkspaceMembersService);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [busy, setBusy] = useState(false);

  const canManage =
    (isOwner || isAdmin) &&
    member.id !== currentUserId &&
    member.permission !== Permission.Owner;

  const runAction = async (
    action: () => Promise<unknown>,
    successTitle: string,
    closeAfter = false,
  ) => {
    setBusy(true);
    try {
      await action();
      notify.success({ title: successTitle });
      membersService.members.revalidate();
      if (closeAfter) setConfirmRemove(false);
    } catch (err) {
      notify.error({
        title: t["com.myoxus.common.operation-failed"](),
        message: UserFriendlyError.fromAny(err).message,
      });
    } finally {
      setBusy(false);
    }
  };

  if (!canManage) return null;

  const pending = member.status === WorkspaceMemberStatus.UnderReview;

  return (
    <>
      <Menu
        items={
          <>
            {pending ? (
              <>
                <MenuItem
                  disabled={busy}
                  onSelect={() =>
                    void runAction(
                      () => membersService.approveMember(member.id),
                      t["com.myoxus.member.approve.notify.title"](),
                    )
                  }
                >
                  {t["com.myoxus.member.approve"]()}
                </MenuItem>
                <MenuItem
                  type="danger"
                  disabled={busy}
                  onSelect={() =>
                    void runAction(
                      () => membersService.revokeMember(member.id),
                      t["com.myoxus.member.decline.notify.title"](),
                    )
                  }
                >
                  {t["com.myoxus.member.decline"]()}
                </MenuItem>
              </>
            ) : (
              ASSIGNABLE_ROLES.map((entry) => (
                <MenuItem
                  key={entry.permission}
                  selected={member.permission === entry.permission}
                  disabled={busy}
                  onSelect={() =>
                    void runAction(
                      () =>
                        membersService.adjustMemberPermission(
                          member.id,
                          entry.permission,
                        ),
                      t["com.myoxus.member.change.notify.title"](),
                    )
                  }
                >
                  {t[entry.labelKey]()}
                </MenuItem>
              ))
            )}
            <MenuItem
              type="danger"
              disabled={busy}
              onSelect={() => setConfirmRemove(true)}
            >
              {t["com.myoxus.member.remove"]()}
            </MenuItem>
          </>
        }
      >
        <IconButton icon={<MoreHorizontalIcon />} aria-label={t["Members"]()} />
      </Menu>

      <ConfirmModal
        open={confirmRemove}
        title={t["com.myoxus.member.remove.confirm.title"]()}
        description={t["com.myoxus.member.remove.confirm.description"]()}
        confirmText={t["com.myoxus.member.remove.confirm.confirm-button"]()}
        cancelText={t["com.myoxus.member.remove.confirm.cancel"]()}
        confirmButtonOptions={{ variant: "error", loading: busy }}
        onConfirm={() =>
          void runAction(
            () => membersService.revokeMember(member.id),
            t["com.myoxus.member.remove.notify.title"](),
            true,
          )
        }
        onCancel={() => setConfirmRemove(false)}
      />
    </>
  );
}

/** Paginated workspace member directory with role badges and management menus. */
export function MemberList() {
  const t = useI18n();
  const membersService = useService(WorkspaceMembersService);
  const permission = useService(WorkspacePermissionService).permission;
  const account = useLiveData(useService(AuthService).session.account$);

  const members = useLiveData(membersService.members.pageMembers$);
  const count = useLiveData(membersService.members.memberCount$) ?? 0;
  const pageNum = useLiveData(membersService.members.pageNum$);
  const loading = useLiveData(membersService.members.isLoading$);
  const error = useLiveData(membersService.members.error$);
  const isOwner = Boolean(useLiveData(permission.isOwner$));
  const isAdmin = Boolean(useLiveData(permission.isAdmin$));

  useEffect(() => {
    membersService.members.revalidate();
  }, [membersService]);

  if (error) {
    return (
      <SettingsNotice
        tone="error"
        title={t["com.myoxus.settings.common.load-error"]()}
      >
        <MyoxusText>{UserFriendlyError.fromAny(error).message}</MyoxusText>
      </SettingsNotice>
    );
  }

  if (loading && !members) return <MemberListFallback />;

  if (!members || members.length === 0) {
    return <SettingsControlEmpty>{t["Members hint"]()}</SettingsControlEmpty>;
  }

  const showPager = count > membersService.members.PAGE_SIZE;

  return (
    <Stack gap="sm">
      <SettingsControlList>
        {members.map((member) => (
          <SurfaceListItem
            key={member.id}
            component="div"
            appearance="row"
            density="compact"
            layout="row"
            alignItems="center"
            justifyContent="space-between"
            data-testid="member-item"
          >
            <Avatar
              size="sm"
              url={member.avatarUrl}
              name={member.name}
              colorfulFallback
            />
            <SurfaceListItemMain compact grow>
              <SettingsListItemTitle truncate>
                {member.name}
              </SettingsListItemTitle>
              <SettingsListItemMeta>{member.email}</SettingsListItemMeta>
            </SurfaceListItemMain>
            <SurfaceListMeta layout="row-cluster">
              <Badge>{member.permission}</Badge>
              <MemberOptions
                member={member}
                isOwner={isOwner}
                isAdmin={isAdmin}
                currentUserId={account?.id}
              />
            </SurfaceListMeta>
          </SurfaceListItem>
        ))}
      </SettingsControlList>

      {showPager ? (
        <Pagination
          totalCount={count}
          countPerPage={membersService.members.PAGE_SIZE}
          pageNum={pageNum}
          onPageChange={(_skip, nextPage) =>
            membersService.members.setPageNum(nextPage)
          }
        />
      ) : null}
    </Stack>
  );
}

function InviteMemberDialog({
  open,
  onClose,
}: InviteWorkspaceMemberModalProps) {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const membersService = useService(WorkspaceMembersService);
  const shareSetting = useService(WorkspaceShareSettingService).sharePreview;
  const inviteLink = useLiveData(shareSetting.inviteLink$);

  const [tab, setTab] = useState("existing");
  const [expireTime, setExpireTime] = useState<WorkspaceInviteLinkExpireTime>(
    WorkspaceInviteLinkExpireTime.OneWeek,
  );
  const [submitting, setSubmitting] = useState(false);

  const form = useForm({ initialValues: { emails: "" } });

  const handleEmailInvite = useAsyncCallback(async () => {
    const parsed = form.values.emails
      .split(/[\s,;]+/)
      .map((item) => item.trim())
      .filter(Boolean);
    if (parsed.length === 0 || submitting) return;
    setSubmitting(true);
    try {
      await membersService.inviteMembers(parsed);
      notify.success({
        title: t["com.myoxus.member.invite.notify.title"]({
          successCount: String(parsed.length),
          failedCount: "0",
        }),
      });
      form.reset();
      membersService.members.revalidate();
    } catch (err) {
      notify.error({
        title: t["com.myoxus.common.operation-failed"](),
        message: UserFriendlyError.fromAny(err).message,
      });
    } finally {
      setSubmitting(false);
    }
  }, [form, membersService, submitting, t]);

  const handleGenerateLink = useAsyncCallback(async () => {
    setSubmitting(true);
    try {
      await membersService.generateInviteLink(expireTime);
      await shareSetting.waitForRevalidation();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setSubmitting(false);
    }
  }, [expireTime, membersService, shareSetting]);

  const handleRevokeLink = useAsyncCallback(async () => {
    setSubmitting(true);
    try {
      await membersService.revokeInviteLink();
      await shareSetting.waitForRevalidation();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setSubmitting(false);
    }
  }, [membersService, shareSetting]);

  return (
    <Modal
      open={open}
      width="lg"
      title={t["com.myoxus.member.invite.title"]()}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <Tabs value={tab} onChange={(val) => val && setTab(val)}>
        <TabsList>
          <TabsTrigger value="existing">
            {t["com.myoxus.workspace.invite.existing-user.title"]()}
          </TabsTrigger>
          <TabsTrigger value="email">
            {t["com.myoxus.member.invite.email-invite"]()}
          </TabsTrigger>
          <TabsTrigger value="link">
            {t["com.myoxus.member.invite.invite-link"]()}
          </TabsTrigger>
        </TabsList>

        <TabsContent value="existing">
          <ExistingUserInviteDialog workspaceId={workspace.id} />
        </TabsContent>

        <TabsContent value="email">
          <Stack gap="sm">
            <Input
              value={form.values.emails}
              placeholder={t["com.myoxus.member.invite.email-placeholder"]()}
              onChange={(val) => form.setFieldValue("emails", val)}
              onEnter={handleEmailInvite}
            />
            <Group justify="flex-end">
              <Button onClick={onClose}>
                {t["com.myoxus.inviteModal.button.cancel"]()}
              </Button>
              <Button
                variant="primary"
                loading={submitting}
                disabled={!form.values.emails.trim()}
                onClick={handleEmailInvite}
              >
                {t["com.myoxus.member.invite.send-invites"]()}
              </Button>
            </Group>
          </Stack>
        </TabsContent>

        <TabsContent value="link">
          <Stack gap="sm">
            <FormSelect
              label={t["com.myoxus.member.invite.invite-link"]()}
              value={expireTime}
              data={LINK_EXPIRATIONS.map((entry) => ({
                value: entry.value,
                label: t["com.myoxus.member.invite.expiration-date"]({
                  number: entry.days,
                }),
              }))}
              onChange={(val) => {
                if (val) setExpireTime(val as WorkspaceInviteLinkExpireTime);
              }}
            />
            {inviteLink?.link ? (
              <Group gap="xs" wrap="nowrap">
                <Input value={inviteLink.link} readOnly />
                <Button
                  onClick={() => {
                    void navigator.clipboard?.writeText(inviteLink.link);
                    notify.success({ title: t["Copied link to clipboard"]() });
                  }}
                >
                  {t["com.myoxus.member.invite.copy"]()}
                </Button>
                <Button
                  variant="error"
                  loading={submitting}
                  onClick={handleRevokeLink}
                >
                  {t["com.myoxus.member.revoke"]()}
                </Button>
              </Group>
            ) : (
              <Button
                variant="primary"
                loading={submitting}
                onClick={handleGenerateLink}
              >
                {t["com.myoxus.member.invite.generate"]()}
              </Button>
            )}
          </Stack>
        </TabsContent>
      </Tabs>
    </Modal>
  );
}

/** Server-backed workspace members page with invite dialog and role management. */
export function CloudWorkspaceMembersPanel() {
  const t = useI18n();
  const permission = useService(WorkspacePermissionService).permission;
  const isOwnerOrAdmin = useLiveData(permission.isOwnerOrAdmin$);
  const [inviteOpen, setInviteOpen] = useState(false);

  return (
    <SettingsPage
      title={t["Members"]()}
      subtitle={t["com.myoxus.member.description"]()}
    >
      <SettingsSection
        title={t["Members"]()}
        actions={
          isOwnerOrAdmin ? (
            <Button variant="primary" onClick={() => setInviteOpen(true)}>
              {t["Invite Members"]()}
            </Button>
          ) : null
        }
      >
        <MemberList />
      </SettingsSection>

      <InviteMemberDialog
        open={inviteOpen}
        onClose={() => setInviteOpen(false)}
      />
    </SettingsPage>
  );
}

function LocalMembersPlaceholder({
  showEnableCloud,
}: {
  showEnableCloud: boolean;
}) {
  const t = useI18n();
  return (
    <SettingsPage title={t["Members"]()} subtitle={t["Members hint"]()}>
      {showEnableCloud ? (
        <SettingsSection title={t["Enable cloud hint"]()}>
          <EnableCloudPanel />
        </SettingsSection>
      ) : (
        <SettingsControlEmpty>{t["Members hint"]()}</SettingsControlEmpty>
      )}
    </SettingsPage>
  );
}

/** Top-level Workspace Members settings tab switching between server and local modes. */
export function MembersPanel() {
  const workspace = useService(WorkspaceService).workspace;
  if (workspace.flavour === "local") {
    return (
      <LocalMembersPlaceholder showEnableCloud={canUseLocalWorkspaces()} />
    );
  }
  return <CloudWorkspaceMembersPanel />;
}
