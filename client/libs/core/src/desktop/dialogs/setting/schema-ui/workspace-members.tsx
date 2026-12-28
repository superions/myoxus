// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { Upload } from "@myoxus/core/components/pure/file-upload";
import {
  type Member,
  WorkspaceMembersService,
} from "@myoxus/core/modules/permissions";
import { WorkspaceQuotaService } from "@myoxus/core/modules/quota";
import { AuthService } from "@myoxus/core/modules/server";
import { WorkspaceShareSettingService } from "@myoxus/core/modules/share-setting";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { canUseLocalWorkspaces } from "@myoxus/core/modules/workspace/local-workspace-capability";
import { copyTextToClipboard } from "@myoxus/core/utils/clipboard";
import { emailRegex } from "@myoxus/core/utils/email-regex";
import { UNTITLED_WORKSPACE_NAME } from "@myoxus/env/constant";
import { UserFriendlyError } from "@myoxus/error";
import {
  Permission,
  WorkspaceInviteLinkExpireTime,
  WorkspaceMemberStatus,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { ImportIcon, MoreVerticalIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Avatar,
  Badge,
  Button,
  ConfirmModal,
  FieldError,
  FormSelect,
  Group,
  IconButton,
  Input,
  Menu,
  MenuItem,
  MenuSeparator,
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

const STANDARD_ROLES: readonly {
  readonly permission: Permission;
  readonly labelKey: "Reader" | "Commenter" | "Collaborator" | "Manager";
}[] = [
  { permission: Permission.Reader, labelKey: "Reader" },
  { permission: Permission.Commenter, labelKey: "Commenter" },
  { permission: Permission.Collaborator, labelKey: "Collaborator" },
  { permission: Permission.Manager, labelKey: "Manager" },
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

function roleLabelKey(permission: Permission) {
  return permission === Permission.External
    ? "com.myoxus.workspace-content-operation.role.external"
    : permission;
}

function getMemberStatusKey(member: Member): string {
  switch (member.status) {
    case WorkspaceMemberStatus.NeedMoreSeat:
      return "insufficient-team-seat";
    case WorkspaceMemberStatus.Pending:
      return "Pending";
    case WorkspaceMemberStatus.UnderReview:
      return "Under-Review";
    case WorkspaceMemberStatus.AllocatingSeat:
      return "Allocating Seat";
    case WorkspaceMemberStatus.Accepted:
      return member.permission === Permission.External
        ? "com.myoxus.workspace-content-operation.role.external"
        : member.permission || "Member";
    default:
      return "Member";
  }
}

function getMemberStatusTone(member: Member): "error" | "warning" | "neutral" {
  if (member.status === WorkspaceMemberStatus.NeedMoreSeat) return "error";
  if (member.status !== WorkspaceMemberStatus.Accepted) return "warning";
  return "neutral";
}

function getShouldShowActions(params: {
  member: Member;
  currentAccountId?: string;
  canManageUsers: boolean;
  canManageAdmins: boolean;
  canTransferOwner: boolean;
}): boolean {
  const {
    member,
    currentAccountId,
    canManageUsers,
    canManageAdmins,
    canTransferOwner,
  } = params;
  if (
    !member.directRole ||
    member.id === currentAccountId ||
    member.permission === Permission.Owner
  ) {
    return false;
  }
  return member.directRole === Permission.Admin
    ? canManageAdmins || canTransferOwner
    : canManageUsers || canTransferOwner;
}

function parseCsvEmails(content: string): string[] {
  const found: string[] = [];
  for (const rawLine of content.split(/\r?\n/)) {
    for (const token of rawLine.split(/[,;\s]+/)) {
      const cleaned = token.trim().replace(/^["']|["']$/g, "");
      if (cleaned && emailRegex.test(cleaned)) {
        found.push(cleaned);
      }
    }
  }
  return found;
}

function dedupeEmails(emails: readonly string[]): string[] {
  const seen = new Set<string>();
  const unique: string[] = [];
  for (const raw of emails) {
    const trimmed = raw.trim();
    const key = trimmed.toLocaleLowerCase();
    if (!trimmed || seen.has(key)) continue;
    seen.add(key);
    unique.push(trimmed);
  }
  return unique;
}

/** Loading skeleton fallback for the workspace members list. */
export const MemberListFallback = () => (
  <Stack gap="xs">
    <Skeleton height="2.75rem" />
    <Skeleton height="2.75rem" />
    <Skeleton height="2.75rem" />
  </Stack>
);

export const MembersPanelFallback = () => <MemberListFallback />;

function ConfirmAssignModal({
  open,
  member,
  workspaceName,
  busy,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  member: Member;
  workspaceName: string;
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const t = useI18n();
  const [inputValue, setInputValue] = useState("");
  useEffect(() => {
    if (open) setInputValue("");
  }, [open]);

  const isEquals = workspaceName === inputValue;

  return (
    <ConfirmModal
      open={open}
      title={t["com.myoxus.member.assign.confirm.title"]()}
      confirmText={t["com.myoxus.member.assign.confirm.button"]()}
      cancelText={t["com.myoxus.confirmModal.button.cancel"]()}
      confirmButtonOptions={{
        variant: "error",
        loading: busy,
        disabled: !isEquals || busy,
      }}
      onConfirm={onConfirm}
      onCancel={onCancel}
    >
      <Stack gap="sm">
        <MyoxusText>
          {t["com.myoxus.member.assign.confirm.description"]({
            name: member.name || member.email,
          })}
        </MyoxusText>
        <SettingsNotice tone="warning">
          <Stack gap="xs">
            <MyoxusText>
              {t["com.myoxus.member.assign.confirm.description-1"]()}
            </MyoxusText>
            <MyoxusText>
              {t["com.myoxus.member.assign.confirm.description-2"]()}
            </MyoxusText>
            <MyoxusText>
              {t["com.myoxus.member.assign.confirm.description-3"]()}
            </MyoxusText>
          </Stack>
        </SettingsNotice>
        <MyoxusText tone="secondary" typographySlot="body-small">
          {t["com.myoxus.member.assign.confirm.description-4"]()}
        </MyoxusText>
        <Input
          value={inputValue}
          placeholder={workspaceName}
          onChange={setInputValue}
        />
      </Stack>
    </ConfirmModal>
  );
}

/** Per-member role & lifecycle actions menu guarded by fine-grained workspace RBAC capabilities. */
export function MemberOptions({
  member,
  currentUserId,
  canManageUsers,
  canManageAdmins,
  canTransferOwner,
  workspaceName,
}: {
  member: Member;
  currentUserId?: string;
  canManageUsers: boolean;
  canManageAdmins: boolean;
  canTransferOwner: boolean;
  workspaceName: string;
}) {
  const t = useI18n();
  const membersService = useService(WorkspaceMembersService);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [confirmAssign, setConfirmAssign] = useState(false);
  const [busy, setBusy] = useState(false);

  const show = getShouldShowActions({
    member,
    currentAccountId: currentUserId,
    canManageUsers,
    canManageAdmins,
    canTransferOwner,
  });

  const canManageTarget =
    member.directRole === Permission.Admin ? canManageAdmins : canManageUsers;
  const isAccepted = member.status === WorkspaceMemberStatus.Accepted;
  const isUnderReview = member.status === WorkspaceMemberStatus.UnderReview;
  const isPendingOrSeat =
    member.status === WorkspaceMemberStatus.Pending ||
    member.status === WorkspaceMemberStatus.NeedMoreSeat;

  const runAction = async (
    action: () => Promise<unknown>,
    successTitle: string,
    successMessage?: string,
    onDone?: () => void,
  ) => {
    setBusy(true);
    try {
      await action();
      notify.success({ title: successTitle, message: successMessage });
      membersService.members.revalidate();
      onDone?.();
    } catch (err) {
      notify.error({
        title: t["com.myoxus.common.operation-failed"](),
        message: UserFriendlyError.fromAny(err).message,
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <Menu
        items={
          <>
            {isUnderReview && canManageTarget ? (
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
            ) : null}

            {isAccepted &&
            canManageTarget &&
            member.directRole !== Permission.Owner
              ? STANDARD_ROLES.filter(
                  (entry) => member.directRole !== entry.permission,
                ).map((entry) => (
                  <MenuItem
                    key={entry.permission}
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
              : null}

            {isAccepted &&
            canManageAdmins &&
            member.directRole !== Permission.Owner &&
            member.directRole !== Permission.Admin ? (
              <MenuItem
                disabled={busy}
                onSelect={() =>
                  void runAction(
                    () =>
                      membersService.adjustMemberPermission(
                        member.id,
                        Permission.Admin,
                      ),
                    t["com.myoxus.member.change.notify.title"](),
                  )
                }
              >
                {t["Admin"]()}
              </MenuItem>
            ) : null}

            {isAccepted && canTransferOwner ? (
              <>
                <MenuSeparator />
                <MenuItem
                  disabled={busy}
                  onSelect={() => setConfirmAssign(true)}
                >
                  {t["com.myoxus.member.assign"]()}
                </MenuItem>
              </>
            ) : null}

            {isPendingOrSeat && canManageTarget ? (
              <MenuItem
                type="danger"
                disabled={busy}
                onSelect={() =>
                  void runAction(
                    () => membersService.revokeMember(member.id),
                    t["com.myoxus.member.revoke.notify.title"](),
                  )
                }
              >
                {t["com.myoxus.member.revoke"]()}
              </MenuItem>
            ) : null}

            {isAccepted && canManageTarget ? (
              <MenuItem
                type="danger"
                disabled={busy}
                onSelect={() => setConfirmRemove(true)}
              >
                {t["com.myoxus.member.remove"]()}
              </MenuItem>
            ) : null}
          </>
        }
      >
        <IconButton
          icon={<MoreVerticalIcon />}
          aria-label={t["com.myoxus.member.actions"]({
            name: member.name || member.email,
          })}
          disabled={!show}
        />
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
            undefined,
            () => setConfirmRemove(false),
          )
        }
        onCancel={() => setConfirmRemove(false)}
      />

      <ConfirmAssignModal
        open={confirmAssign}
        member={member}
        workspaceName={workspaceName}
        busy={busy}
        onConfirm={() =>
          void runAction(
            () =>
              membersService.adjustMemberPermission(
                member.id,
                Permission.Owner,
              ),
            t["com.myoxus.member.assign.notify.title"](),
            t["com.myoxus.member.assign.notify.message"]({
              name: member.name || member.email,
            }),
            () => setConfirmAssign(false),
          )
        }
        onCancel={() => setConfirmAssign(false)}
      />
    </>
  );
}

/** Paginated workspace member directory with OU role provenance, localized status badges, and RBAC menus. */
export function MemberList() {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const membersService = useService(WorkspaceMembersService);
  const account = useLiveData(useService(AuthService).session.account$);
  const workspaceName = useLiveData(workspace.name$) || UNTITLED_WORKSPACE_NAME;

  const canManageUsers = useGuard("Workspace_Users_Manage");
  const canManageAdmins = useGuard("Workspace_Administrators_Manage");
  const canTransferOwner = useGuard("Workspace_TransferOwner");

  const members = useLiveData(membersService.members.pageMembers$);
  const count = useLiveData(membersService.members.memberCount$) ?? 0;
  const pageNum = useLiveData(membersService.members.pageNum$);
  const loading = useLiveData(membersService.members.isLoading$);
  const error = useLiveData(membersService.members.error$);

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
        {members.map((member) => {
          const statusKey = getMemberStatusKey(member);
          const statusTone = getMemberStatusTone(member);
          return (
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
                name={member.name || member.email}
                colorfulFallback
              />
              <SurfaceListItemMain compact grow>
                <SettingsListItemTitle truncate>
                  {member.name || member.email}
                </SettingsListItemTitle>
                {member.name ? (
                  <SettingsListItemMeta truncate>
                    {member.email}
                  </SettingsListItemMeta>
                ) : null}
                {member.directRole || member.ouRole ? (
                  <SettingsListItemMeta>
                    {[
                      member.directRole
                        ? t["com.myoxus.member.role.direct"]({
                            role: t.t(roleLabelKey(member.directRole)),
                          })
                        : null,
                      member.ouRole
                        ? t["com.myoxus.member.role.inherited"]({
                            role: t.t(roleLabelKey(member.ouRole)),
                            units: member.ouNames.join(", "),
                          })
                        : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </SettingsListItemMeta>
                ) : null}
              </SurfaceListItemMain>
              <SurfaceListMeta layout="row-cluster">
                <Badge tone={statusTone}>{t.t(statusKey)}</Badge>
                <MemberOptions
                  member={member}
                  currentUserId={account?.id}
                  canManageUsers={canManageUsers}
                  canManageAdmins={canManageAdmins}
                  canTransferOwner={canTransferOwner}
                  workspaceName={workspaceName}
                />
              </SurfaceListMeta>
            </SurfaceListItem>
          );
        })}
      </SettingsControlList>

      {showPager ? (
        <Pagination
          totalCount={count}
          countPerPage={membersService.members.PAGE_SIZE}
          pageNum={pageNum}
          onPageChange={(_skip, nextPage) => {
            membersService.members.setPageNum(nextPage);
            membersService.members.revalidate();
          }}
        />
      ) : null}
    </Stack>
  );
}

function NotifyInviteResult({
  unSuccessInvites,
}: {
  unSuccessInvites: readonly string[];
}) {
  const t = useI18n();
  if (unSuccessInvites.length === 0) {
    return <MyoxusText>{t["Invitation sent hint"]()}</MyoxusText>;
  }
  return (
    <Stack gap="2xs">
      {unSuccessInvites.map((email) => (
        <MyoxusText key={email} typographySlot="body-small">
          {email}
        </MyoxusText>
      ))}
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
  const workspaceQuotaService = useService(WorkspaceQuotaService);
  const shareSetting = useService(WorkspaceShareSettingService).sharePreview;
  const inviteLink = useLiveData(shareSetting.inviteLink$);

  const [tab, setTab] = useState("existing");
  const [expireTime, setExpireTime] = useState<WorkspaceInviteLinkExpireTime>(
    WorkspaceInviteLinkExpireTime.OneWeek,
  );
  const [submitting, setSubmitting] = useState(false);
  const [emailError, setEmailError] = useState<string | null>(null);

  const form = useForm({ initialValues: { emails: "" } });

  const submitBatchInvites = useAsyncCallback(
    async (rawEmails: readonly string[]) => {
      const uniqueEmails = dedupeEmails(rawEmails);
      if (uniqueEmails.length === 0 || submitting) return;
      const invalid = uniqueEmails.filter((email) => !emailRegex.test(email));
      if (invalid.length > 0) {
        setEmailError(t["com.myoxus.auth.sign.email.error"]());
        return;
      }
      setEmailError(null);
      setSubmitting(true);
      try {
        const results = await membersService.inviteMembers(uniqueEmails);
        const unSuccessInvites = results
          .filter((item) => !item.sentSuccess)
          .map((item) => item.email);
        const successCount = uniqueEmails.length - unSuccessInvites.length;
        notify.success({
          title: t["com.myoxus.member.invite.notify.title"]({
            successCount: String(successCount),
            failedCount: String(unSuccessInvites.length),
          }),
          message: <NotifyInviteResult unSuccessInvites={unSuccessInvites} />,
        });
        form.reset();
        membersService.members.revalidate();
        workspaceQuotaService.quota.revalidate();
      } catch (err) {
        notify.error({
          title: t["com.myoxus.common.operation-failed"](),
          message: UserFriendlyError.fromAny(err).message,
        });
      } finally {
        setSubmitting(false);
      }
    },
    [form, membersService, submitting, t, workspaceQuotaService],
  );

  const handleEmailInvite = useAsyncCallback(async () => {
    const parsed = form.values.emails
      .split(/[\s,;]+/)
      .map((item) => item.trim())
      .filter(Boolean);
    await submitBatchInvites(parsed);
  }, [form.values.emails, submitBatchInvites]);

  const handleCsvUpload = useAsyncCallback(
    async (file: File) => {
      const content = await file.text();
      const emails = parseCsvEmails(content);
      if (emails.length === 0) {
        setEmailError(t["com.myoxus.auth.sign.email.error"]());
        return;
      }
      await submitBatchInvites(emails);
    },
    [submitBatchInvites, t],
  );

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
              onChange={(val) => {
                form.setFieldValue("emails", val);
                if (emailError) setEmailError(null);
              }}
              onEnter={handleEmailInvite}
            />
            {emailError ? <FieldError>{emailError}</FieldError> : null}
            <Group justify="space-between" align="center" wrap="wrap">
              <Upload accept="text/csv" fileChange={handleCsvUpload}>
                <Button
                  variant="secondary"
                  prefix={<ImportIcon />}
                  disabled={submitting}
                >
                  {t["com.myoxus.member.invite.import-csv"]()}
                </Button>
              </Upload>
              <Group gap="xs">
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
                    void copyTextToClipboard(inviteLink.link).then((copied) => {
                      if (copied) {
                        notify.success({
                          title: t["Copied link to clipboard"](),
                        });
                      }
                    });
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

/** Server-backed workspace members page with invite dialog and fine-grained RBAC role management. */
export function CloudWorkspaceMembersPanel() {
  const t = useI18n();
  const canManageUsers = useGuard("Workspace_Users_Manage");
  const membersService = useService(WorkspaceMembersService);
  const memberCount = useLiveData(membersService.members.memberCount$) ?? 0;
  const [inviteOpen, setInviteOpen] = useState(false);

  return (
    <SettingsPage
      title={t["Members"]()}
      subtitle={t["com.myoxus.member.description"]()}
    >
      <SettingsSection
        title={`${t["Members"]()} (${memberCount})`}
        actions={
          canManageUsers ? (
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
  onCloseSetting,
  showEnableCloud,
}: {
  onCloseSetting?: () => void;
  showEnableCloud: boolean;
}) {
  const t = useI18n();
  return (
    <SettingsPage title={t["Members"]()} subtitle={t["Members hint"]()}>
      {showEnableCloud ? (
        <SettingsSection title={t["Enable cloud hint"]()}>
          <EnableCloudPanel onCloseSetting={onCloseSetting} />
        </SettingsSection>
      ) : (
        <SettingsControlEmpty>{t["Members hint"]()}</SettingsControlEmpty>
      )}
    </SettingsPage>
  );
}

/** Top-level Workspace Members settings tab switching between server and local modes. */
export function MembersPanel({
  onCloseSetting,
}: {
  onCloseSetting?: () => void;
}) {
  const workspace = useService(WorkspaceService).workspace;
  if (workspace.flavour === "local") {
    return (
      <LocalMembersPlaceholder
        onCloseSetting={onCloseSetting}
        showEnableCloud={canUseLocalWorkspaces()}
      />
    );
  }
  return <CloudWorkspaceMembersPanel />;
}
