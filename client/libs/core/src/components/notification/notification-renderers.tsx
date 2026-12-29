// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalFormatters } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { formatRegionalDate } from "@myoxus/core/modules/i18n/regional-format";
import {
  type Notification,
  NotificationService,
  NotificationType,
} from "@myoxus/core/modules/notification";
import { InvitationService } from "@myoxus/core/modules/server/services/invitation";
import { WorkspacesService } from "@myoxus/core/modules/workspace";
import { extractEmojiIcon } from "@myoxus/core/utils/extract-emoji-icon";
import { UserFriendlyError } from "@myoxus/error";
import { i18nTime, Trans, useI18n } from "@myoxus/i18n";
import {
  AlertTriangleIcon,
  CalendarClockIcon,
  CheckCircleIcon,
  CollaborationIcon,
  EdgelessIcon,
  FileClockIcon,
  NotificationIcon,
  PageIcon,
} from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import {
  Avatar,
  Button,
  Group,
  MyoxusText,
  NotificationPanelEntity,
  NotificationPanelEntityIcon,
  notify,
  ThemeIcon,
} from "@myoxus/ui-facade";
import { type ReactNode, useCallback, useState } from "react";

type DocModeValue = "page" | "edgeless";
type PayloadRecord = Record<string, unknown>;

export interface NotificationRenderContext {
  i18n: ReturnType<typeof useI18n>;
  formatters: ReturnType<typeof useRegionalFormatters>;
  navigate: ReturnType<typeof useNavigateHelper>;
  notifications: NotificationService;
  markRead: (id: string) => Promise<void>;
}

export interface RenderedNotificationDescriptor {
  leading: ReactNode;
  message: ReactNode;
  timestamp: ReactNode;
  actionAriaLabel?: string;
  onActivate?: () => Promise<string | null>;
  controls?: ReactNode;
}

type NotificationRenderer = (
  notification: Notification,
  ctx: NotificationRenderContext,
) => RenderedNotificationDescriptor;

function asRecord(value: unknown): PayloadRecord | null {
  return value !== null && typeof value === "object"
    ? (value as PayloadRecord)
    : null;
}

function nonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

function isDocMode(value: unknown): value is DocModeValue {
  return value === "page" || value === "edgeless";
}

function extractActor(body: PayloadRecord | null): {
  name?: string;
  avatarUrl?: string;
} {
  const actor = asRecord(body?.createdByUser);
  return {
    avatarUrl:
      typeof actor?.avatarUrl === "string" ? actor.avatarUrl : undefined,
    name: typeof actor?.name === "string" ? actor.name : undefined,
  };
}

function extractWorkspaceInfo(body: PayloadRecord | null): {
  id?: string;
  name?: string;
} {
  const ws = asRecord(body?.workspace);
  const directId = nonEmptyString(body?.workspaceId) ?? undefined;
  const nestedId = nonEmptyString(ws?.id) ?? undefined;
  return {
    id: nestedId ?? directId,
    name: typeof ws?.name === "string" ? ws.name : undefined,
  };
}

/** Extracts the associated workspace id from any notification payload when present. */
export function extractNotificationWorkspaceId(
  notification: Notification,
): string | null {
  const body = asRecord(notification.body);
  return extractWorkspaceInfo(body).id ?? null;
}

function ActorAvatar({ body }: { body: PayloadRecord | null }) {
  const actor = extractActor(body);
  return <Avatar name={actor.name} size={32} url={actor.avatarUrl} />;
}

function SystemGlyphBadge({ icon }: { icon: ReactNode }) {
  return (
    <ThemeIcon radius="xl" size="md" variant="light">
      {icon}
    </ThemeIcon>
  );
}

function InlineDocumentTitle({
  children,
  mode,
}: {
  children?: ReactNode;
  mode: DocModeValue;
}) {
  const raw =
    typeof children === "string"
      ? children
      : Array.isArray(children) &&
          children.length === 1 &&
          typeof children[0] === "string"
        ? children[0]
        : null;

  const inlineIconStyle = {
    display: "inline-flex",
    alignItems: "center",
    marginInlineEnd: "var(--mantine-spacing-2xs)",
    verticalAlign: "-0.125em",
  } as const;

  if (raw !== null) {
    const { emoji, rest } = extractEmojiIcon(raw);
    return (
      <span>
        <span aria-hidden="true" style={inlineIconStyle}>
          {emoji ? (
            emoji
          ) : mode === "edgeless" ? (
            <EdgelessIcon />
          ) : (
            <PageIcon />
          )}
        </span>
        <strong>{rest}</strong>
      </span>
    );
  }

  return (
    <span>
      <span aria-hidden="true" style={inlineIconStyle}>
        {mode === "edgeless" ? <EdgelessIcon /> : <PageIcon />}
      </span>
      <strong>{children}</strong>
    </span>
  );
}

function ActorEntity({
  children,
  inactive,
}: {
  children?: ReactNode;
  inactive?: boolean;
}) {
  return (
    <NotificationPanelEntity inactive={inactive}>
      {children}
    </NotificationPanelEntity>
  );
}

function WorkspaceEntity({
  children,
  inactive,
}: {
  children?: ReactNode;
  inactive?: boolean;
}) {
  return (
    <NotificationPanelEntity inactive={inactive}>
      <NotificationPanelEntityIcon>
        <CollaborationIcon aria-hidden="true" />
      </NotificationPanelEntityIcon>
      {children}
    </NotificationPanelEntity>
  );
}

interface DocumentTarget {
  workspaceId: string;
  docId: string;
  docTitle: string;
  mode: DocModeValue;
  blockId?: string;
  elementId?: string;
}

function parseDocumentTarget(
  body: PayloadRecord | null,
  untitled: string,
): DocumentTarget | null {
  const workspaceId = extractWorkspaceInfo(body).id;
  const doc = asRecord(body?.doc);
  const docId = nonEmptyString(doc?.id);
  const mode = doc?.mode;
  if (!workspaceId || !docId || !isDocMode(mode)) return null;
  return {
    blockId: nonEmptyString(doc?.blockId) ?? undefined,
    docId,
    docTitle: nonEmptyString(doc?.title) ?? untitled,
    elementId: nonEmptyString(doc?.elementId) ?? undefined,
    mode,
    workspaceId,
  };
}

interface CommentTarget {
  workspaceId: string;
  commentId: string;
  docId: string;
  docTitle: string;
  mode: DocModeValue;
}

function parseCommentTarget(
  body: PayloadRecord | null,
  untitled: string,
): CommentTarget | null {
  const workspaceId = extractWorkspaceInfo(body).id;
  const commentId = nonEmptyString(body?.commentId);
  const doc = asRecord(body?.doc);
  const docId = nonEmptyString(doc?.id);
  const mode = doc?.mode;
  if (!workspaceId || !commentId || !docId || !isDocMode(mode)) return null;
  return {
    commentId,
    docId,
    docTitle: nonEmptyString(doc?.title) ?? untitled,
    mode,
    workspaceId,
  };
}

interface DatabaseRowTarget {
  workspaceId: string;
  databaseId: string;
  rowId: string;
  rowTitle: string;
  targetKind: "Task" | "DatabaseRow";
}

function parseDatabaseTarget(
  body: PayloadRecord | null,
  requireTask: boolean,
): DatabaseRowTarget | null {
  if (!body || body.state !== "Available") return null;
  const kind = body.targetKind;
  if (kind !== "Task" && kind !== "DatabaseRow") return null;
  if (requireTask && kind !== "Task") return null;
  const workspaceId = nonEmptyString(body.workspaceId);
  const databaseId = nonEmptyString(body.databaseId);
  const rowId = nonEmptyString(body.rowId);
  if (
    !workspaceId ||
    !databaseId ||
    !rowId ||
    typeof body.rowTitle !== "string"
  ) {
    return null;
  }
  return {
    databaseId,
    rowId,
    rowTitle: body.rowTitle,
    targetKind: kind,
    workspaceId,
  };
}

interface DatabaseReminderTarget extends DatabaseRowTarget {
  fieldId: string;
  fieldName: string;
  scheduledFor: string;
  allDay: boolean;
  timeZone: string | null;
}

function parseReminderTarget(
  body: PayloadRecord | null,
): DatabaseReminderTarget | null {
  const base = parseDatabaseTarget(body, false);
  if (!base || !body) return null;
  const fieldId = nonEmptyString(body.fieldId);
  const scheduledFor = nonEmptyString(body.scheduledFor);
  if (
    !fieldId ||
    typeof body.fieldName !== "string" ||
    !scheduledFor ||
    Number.isNaN(Date.parse(scheduledFor)) ||
    typeof body.allDay !== "boolean" ||
    (body.timeZone !== null && typeof body.timeZone !== "string")
  ) {
    return null;
  }
  return {
    ...base,
    allDay: body.allDay,
    fieldId,
    fieldName: body.fieldName,
    scheduledFor,
    timeZone: body.timeZone,
  };
}

const RESOURCE_KIND_KEYS = {
  blob: "com.myoxus.workspace-content-operation.kind.file",
  collection: "com.myoxus.workspace-content-operation.kind.collection",
  database: "com.myoxus.workspace-content-operation.kind.database",
  document: "com.myoxus.workspace-content-operation.kind.document",
  folder: "com.myoxus.workspace-content-operation.kind.folder",
  tag: "com.myoxus.workspace-content-operation.kind.tag",
} as const;

function relativeTimestamp(
  notification: Notification,
  ctx?: NotificationRenderContext,
): ReactNode {
  const relative = i18nTime(notification.createdAt, { relative: true });
  const parsed = new Date(notification.createdAt);
  if (Number.isNaN(parsed.getTime())) return relative;
  const clock = ctx?.formatters?.formatTime?.(notification.createdAt);
  if (!clock) return relative;
  if (typeof relative === "string" && relative.includes(clock)) {
    return relative;
  }
  return `${relative} · ${clock}`;
}

function unavailableDescriptor(
  notification: Notification,
  ctx: NotificationRenderContext,
  key:
    | "com.myoxus.notification.unsupported"
    | "com.myoxus.notification.document-change-unavailable"
    | "com.myoxus.reference.target-unavailable"
    | "com.myoxus.database.reminder.notification-unavailable" = "com.myoxus.notification.unsupported",
  leading: ReactNode = <Avatar size={32} />,
): RenderedNotificationDescriptor {
  return {
    leading,
    message: ctx.i18n[key](),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

async function verifyAndOpenDocument(
  notification: Notification,
  target: DocumentTarget,
  ctx: NotificationRenderContext,
): Promise<string | null> {
  try {
    const exists = await ctx.notifications.documentTargetExists(
      target.workspaceId,
      target.docId,
    );
    if (!exists) {
      return ctx.i18n["com.myoxus.workbench.route.not-found.description"]();
    }
  } catch (error) {
    return UserFriendlyError.fromAny(error).message;
  }
  track.$.sidebar.notifications.clickNotification({
    item: "read",
    type: notification.type,
  });
  ctx.navigate.jumpToPageBlock(
    target.workspaceId,
    target.docId,
    target.mode,
    target.blockId ? [target.blockId] : undefined,
    target.elementId ? [target.elementId] : undefined,
  );
  void ctx.markRead(notification.id);
  return null;
}

async function verifyAndOpenComment(
  notification: Notification,
  target: CommentTarget,
  ctx: NotificationRenderContext,
): Promise<string | null> {
  try {
    const exists = await ctx.notifications.documentTargetExists(
      target.workspaceId,
      target.docId,
    );
    if (!exists) {
      return ctx.i18n["com.myoxus.workbench.route.not-found.description"]();
    }
  } catch (error) {
    return UserFriendlyError.fromAny(error).message;
  }
  track.$.sidebar.notifications.clickNotification({
    item: "read",
    type: notification.type,
  });
  ctx.navigate.jumpToPageComment(
    target.workspaceId,
    target.docId,
    target.commentId,
    target.mode,
  );
  void ctx.markRead(notification.id);
  return null;
}

function openDatabaseRowTarget(
  notification: Notification,
  target: DatabaseRowTarget,
  ctx: NotificationRenderContext,
): () => Promise<string | null> {
  return async () => {
    track.$.sidebar.notifications.clickNotification({
      item: "read",
      type: notification.type,
    });
    ctx.navigate.jumpToDatabaseRow(
      target.workspaceId,
      target.databaseId,
      target.rowId,
    );
    void ctx.markRead(notification.id);
    return null;
  };
}

function databaseActionLabel(
  kind: "Task" | "DatabaseRow",
  i18n: ReturnType<typeof useI18n>,
): string {
  return kind === "Task"
    ? i18n["com.myoxus.database.tasks.open-task"]()
    : i18n["com.myoxus.database.row.open-details"]();
}

function InvitationControls({
  inviteId,
  markRead,
  notificationId,
  workspaceId,
}: {
  inviteId?: string;
  markRead: (id: string) => Promise<void>;
  notificationId: string;
  workspaceId: string;
}) {
  const i18n = useI18n();
  const invitationService = useService(InvitationService);
  const workspacesService = useService(WorkspacesService);
  const navigate = useNavigateHelper();
  const [accepting, setAccepting] = useState(false);
  const [joined, setJoined] = useState(false);

  const handleAccept = useCallback(async () => {
    if (!inviteId || accepting) return;
    track.$.sidebar.notifications.clickNotification({
      button: "accept",
      item: "button",
      type: NotificationType.Invitation,
    });
    setAccepting(true);
    try {
      const accepted = await invitationService.acceptInvite(inviteId);
      if (!accepted) {
        notify.error({
          message: i18n["com.myoxus.expired.page.new-subtitle"](),
          title: i18n["com.myoxus.expired.page.title"](),
        });
        await markRead(notificationId);
        return;
      }
      await workspacesService.list.waitForRevalidation();
      await markRead(notificationId);
      setJoined(true);
    } catch (error) {
      const friendly = UserFriendlyError.fromAny(error);
      if (friendly.is("ALREADY_IN_SPACE")) {
        await workspacesService.list.waitForRevalidation();
        await markRead(notificationId);
        setJoined(true);
      } else {
        notify.error(friendly);
      }
    } finally {
      setAccepting(false);
    }
  }, [
    accepting,
    i18n,
    invitationService,
    inviteId,
    markRead,
    notificationId,
    workspacesService,
  ]);

  if (joined) {
    return (
      <Group gap="xs" wrap="wrap">
        <MyoxusText tone="secondary" typographySlot="caption">
          {i18n["com.myoxus.notification.invitation.joined"]()}
        </MyoxusText>
        <Button
          onClick={() => {
            track.$.sidebar.notifications.clickNotification({
              button: "open",
              item: "button",
              type: NotificationType.Invitation,
            });
            navigate.jumpToPage(workspaceId, "home");
            void markRead(notificationId);
          }}
          variant="primary"
        >
          {i18n["com.myoxus.notification.invitation.switch"]()}
        </Button>
      </Group>
    );
  }

  return (
    <Group gap="xs">
      <Button
        loading={accepting}
        onClick={() => void handleAccept()}
        variant="secondary"
      >
        {i18n["com.myoxus.notification.invitation.accept"]()}
      </Button>
    </Group>
  );
}

function renderMention(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const target = parseDocumentTarget(body, ctx.i18n["Untitled"]());
  if (!target) {
    return unavailableDescriptor(
      notification,
      ctx,
      "com.myoxus.notification.unsupported",
    );
  }
  const hasActor = Boolean(body?.createdByUser);
  const username =
    extractActor(body).name ?? ctx.i18n["com.myoxus.inactive-member"]();
  return {
    leading: <ActorAvatar body={body} />,
    message: (
      <Trans
        components={{
          1: <ActorEntity inactive={!hasActor} />,
          2: <InlineDocumentTitle mode={target.mode} />,
        }}
        i18nKey="com.myoxus.notification.mention"
        values={{ docTitle: target.docTitle, username }}
      />
    ),
    onActivate: () => verifyAndOpenDocument(notification, target, ctx),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderDocumentChanged(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const target = parseDocumentTarget(body, ctx.i18n["Untitled"]());
  if (!target) {
    return unavailableDescriptor(
      notification,
      ctx,
      "com.myoxus.notification.document-change-unavailable",
    );
  }
  const hasActor = Boolean(body?.createdByUser);
  const username =
    extractActor(body).name ?? ctx.i18n["com.myoxus.inactive-member"]();
  const otherActorCount =
    typeof body?.otherActorCount === "number" && body.otherActorCount > 0
      ? body.otherActorCount
      : 0;
  return {
    leading: <ActorAvatar body={body} />,
    message:
      otherActorCount > 0 ? (
        <Trans
          components={{
            1: <ActorEntity inactive={!hasActor} />,
            2: <InlineDocumentTitle mode={target.mode} />,
          }}
          i18nKey="com.myoxus.notification.document-changed-many"
          values={{
            count: otherActorCount,
            docTitle: target.docTitle,
            username,
          }}
        />
      ) : (
        <Trans
          components={{
            1: <ActorEntity inactive={!hasActor} />,
            2: <InlineDocumentTitle mode={target.mode} />,
          }}
          i18nKey="com.myoxus.notification.document-changed"
          values={{ docTitle: target.docTitle, username }}
        />
      ),
    onActivate: () => verifyAndOpenDocument(notification, target, ctx),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderCommentFactory(
  i18nKey:
    | "com.myoxus.notification.comment"
    | "com.myoxus.notification.comment-mention",
): NotificationRenderer {
  return (notification, ctx) => {
    const body = asRecord(notification.body);
    const target = parseCommentTarget(body, ctx.i18n["Untitled"]());
    if (!target) {
      return unavailableDescriptor(
        notification,
        ctx,
        "com.myoxus.notification.unsupported",
      );
    }
    const hasActor = Boolean(body?.createdByUser);
    const username =
      extractActor(body).name ?? ctx.i18n["com.myoxus.inactive-member"]();
    return {
      leading: <ActorAvatar body={body} />,
      message: (
        <Trans
          components={{
            1: <ActorEntity inactive={!hasActor} />,
            2: <InlineDocumentTitle mode={target.mode} />,
          }}
          i18nKey={i18nKey}
          values={{ docTitle: target.docTitle, username }}
        />
      ),
      onActivate: () => verifyAndOpenComment(notification, target, ctx),
      timestamp: relativeTimestamp(notification, ctx),
    };
  };
}

function renderDatabaseRowAssigned(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const target = parseDatabaseTarget(body, false);
  const leading = <SystemGlyphBadge icon={<NotificationIcon />} />;
  if (!target) {
    return unavailableDescriptor(
      notification,
      ctx,
      "com.myoxus.reference.target-unavailable",
      leading,
    );
  }
  const message =
    target.targetKind === "Task"
      ? ctx.i18n["com.myoxus.notification.database-row-assigned.task"]({
          title: target.rowTitle,
        })
      : ctx.i18n["com.myoxus.notification.database-row-assigned.row"]({
          title: target.rowTitle,
        });
  return {
    actionAriaLabel: databaseActionLabel(target.targetKind, ctx.i18n),
    leading,
    message,
    onActivate: openDatabaseRowTarget(notification, target, ctx),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderDatabaseTaskChanged(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const target = parseDatabaseTarget(body, true);
  const leading = <SystemGlyphBadge icon={<NotificationIcon />} />;
  if (!target) {
    return unavailableDescriptor(
      notification,
      ctx,
      "com.myoxus.reference.target-unavailable",
      leading,
    );
  }
  return {
    actionAriaLabel: databaseActionLabel("Task", ctx.i18n),
    leading,
    message: ctx.i18n["com.myoxus.notification.database-task-changed"]({
      title: target.rowTitle,
    }),
    onActivate: openDatabaseRowTarget(notification, target, ctx),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderDatabaseRowReminder(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const target = parseReminderTarget(body);
  const leading = <SystemGlyphBadge icon={<NotificationIcon />} />;
  if (!target) {
    return unavailableDescriptor(
      notification,
      ctx,
      "com.myoxus.database.reminder.notification-unavailable",
      leading,
    );
  }
  const formattedTime = target.allDay
    ? formatRegionalDate(target.scheduledFor, {
        ...ctx.formatters.preferences,
        timezone: target.timeZone || "UTC",
      })
    : ctx.formatters.formatDateTime(target.scheduledFor);
  return {
    actionAriaLabel: databaseActionLabel(target.targetKind, ctx.i18n),
    leading,
    message: ctx.i18n["com.myoxus.database.reminder.notification"]({
      fieldName: target.fieldName,
      rowTitle: target.rowTitle,
    }),
    onActivate: openDatabaseRowTarget(notification, target, ctx),
    timestamp: formattedTime,
  };
}

function renderCalendarReminder(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const title =
    nonEmptyString(body?.event_title) ??
    ctx.i18n["com.myoxus.integration.calendar.untitled-event"]();
  const startsAt = nonEmptyString(body?.starts_at);
  const timestamp =
    startsAt && !Number.isNaN(Date.parse(startsAt))
      ? ctx.formatters.formatDateTime(startsAt)
      : relativeTimestamp(notification, ctx);
  return {
    leading: <SystemGlyphBadge icon={<CalendarClockIcon />} />,
    message: title,
    timestamp,
  };
}

function renderCalendarProtocolReady(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const workspaceId = nonEmptyString(body?.workspaceId);
  const protocolExternalId = nonEmptyString(body?.protocolExternalId);
  const title =
    nonEmptyString(body?.eventTitle) ??
    ctx.i18n["com.myoxus.integration.calendar.untitled-event"]();
  const startsAt = nonEmptyString(body?.startsAt);
  const timestamp =
    startsAt && !Number.isNaN(Date.parse(startsAt))
      ? ctx.formatters.formatDateTime(startsAt)
      : relativeTimestamp(notification, ctx);
  const target: DocumentTarget | null =
    workspaceId && protocolExternalId
      ? {
          workspaceId,
          docId: protocolExternalId,
          docTitle: title,
          mode: "page",
        }
      : null;

  return {
    leading: <SystemGlyphBadge icon={<CalendarClockIcon />} />,
    message: ctx.i18n["com.myoxus.notification.calendar-protocol-ready"]({
      title,
    }),
    onActivate: target
      ? () => verifyAndOpenDocument(notification, target, ctx)
      : undefined,
    timestamp,
  };
}

function renderWorkspaceContentMoved(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const count =
    typeof body?.resourceCount === "number" &&
    Number.isInteger(body.resourceCount) &&
    body.resourceCount > 0
      ? body.resourceCount
      : null;
  const rawKinds = Array.isArray(body?.resourceKinds) ? body.resourceKinds : [];
  const kindLabels = Array.from(
    new Set(
      rawKinds.flatMap((entry) => {
        if (typeof entry !== "string") return [];
        const normalized = entry.trim().toLowerCase();
        const key =
          RESOURCE_KIND_KEYS[normalized as keyof typeof RESOURCE_KIND_KEYS];
        return key ? [ctx.i18n[key]()] : [];
      }),
    ),
  );

  const message =
    count !== null && kindLabels.length > 0
      ? ctx.i18n["com.myoxus.workspace-content-operation.notification.count"]({
          count: String(count),
          kinds: kindLabels.join(", "),
        })
      : count !== null
        ? ctx.i18n[
            "com.myoxus.workspace-content-operation.notification.count-only"
          ]({ count: String(count) })
        : ctx.i18n[
            "com.myoxus.workspace-content-operation.notification.generic"
          ]();

  return {
    leading: <SystemGlyphBadge icon={<NotificationIcon />} />,
    message,
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderInvitation(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const hasActor = Boolean(body?.createdByUser);
  const hasWorkspace = Boolean(asRecord(body?.workspace));
  const username =
    extractActor(body).name ?? ctx.i18n["com.myoxus.inactive-member"]();
  const workspace = extractWorkspaceInfo(body);
  const workspaceName =
    workspace.name ?? ctx.i18n["com.myoxus.inactive-workspace"]();
  const inviteId = nonEmptyString(body?.inviteId) ?? undefined;
  return {
    controls:
      hasWorkspace && workspace.id ? (
        <InvitationControls
          inviteId={inviteId}
          markRead={ctx.markRead}
          notificationId={notification.id}
          workspaceId={workspace.id}
        />
      ) : undefined,
    leading: <ActorAvatar body={body} />,
    message: (
      <Trans
        components={{
          1: <ActorEntity inactive={!hasActor} />,
          2: <WorkspaceEntity inactive={!hasWorkspace} />,
        }}
        i18nKey="com.myoxus.notification.invitation"
        values={{ username, workspaceName }}
      />
    ),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderWorkspaceMembersLink(
  notification: Notification,
  ctx: NotificationRenderContext,
  params: {
    leading: ReactNode;
    message: ReactNode;
    workspaceId?: string;
  },
): RenderedNotificationDescriptor {
  return {
    leading: params.leading,
    message: params.message,
    onActivate: params.workspaceId
      ? async () => {
          track.$.sidebar.notifications.clickNotification({
            item: "read",
            type: notification.type,
          });
          ctx.navigate.jumpToWorkspaceSettings(
            params.workspaceId!,
            "workspace:members",
          );
          void ctx.markRead(notification.id);
          return null;
        }
      : undefined,
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderInvitationAccepted(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const hasActor = Boolean(body?.createdByUser);
  const username =
    extractActor(body).name ?? ctx.i18n["com.myoxus.inactive-member"]();
  const workspace = extractWorkspaceInfo(body);
  return renderWorkspaceMembersLink(notification, ctx, {
    leading: <ActorAvatar body={body} />,
    message: (
      <Trans
        components={{ 1: <ActorEntity inactive={!hasActor} /> }}
        i18nKey="com.myoxus.notification.invitation-accepted"
        values={{ username }}
      />
    ),
    workspaceId: workspace.id,
  });
}

function renderInvitationBlocked(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const hasWorkspace = Boolean(asRecord(body?.workspace));
  const workspace = extractWorkspaceInfo(body);
  const workspaceName =
    workspace.name ?? ctx.i18n["com.myoxus.inactive-workspace"]();
  return renderWorkspaceMembersLink(notification, ctx, {
    leading: <SystemGlyphBadge icon={<CollaborationIcon />} />,
    message: (
      <Trans
        components={{ 1: <WorkspaceEntity inactive={!hasWorkspace} /> }}
        i18nKey="com.myoxus.notification.invitation-blocked"
        values={{ workspaceName }}
      />
    ),
    workspaceId: hasWorkspace ? workspace.id : undefined,
  });
}

function renderMemberApproval(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const hasActor = Boolean(body?.createdByUser);
  const hasWorkspace = Boolean(asRecord(body?.workspace));
  const username =
    extractActor(body).name ?? ctx.i18n["com.myoxus.inactive-member"]();
  const workspace = extractWorkspaceInfo(body);
  const workspaceName =
    workspace.name ?? ctx.i18n["com.myoxus.inactive-workspace"]();
  return renderWorkspaceMembersLink(notification, ctx, {
    leading: <ActorAvatar body={body} />,
    message: (
      <Trans
        components={{
          1: <ActorEntity inactive={!hasActor} />,
          2: <WorkspaceEntity inactive={!hasWorkspace} />,
        }}
        i18nKey="com.myoxus.notification.invitation-review-request"
        values={{ username, workspaceName }}
      />
    ),
    workspaceId: hasWorkspace ? workspace.id : undefined,
  });
}

function renderMemberApprovalDeclined(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const hasActor = Boolean(body?.createdByUser);
  const hasWorkspace = Boolean(asRecord(body?.workspace));
  const username =
    extractActor(body).name ?? ctx.i18n["com.myoxus.inactive-member"]();
  const workspaceName =
    extractWorkspaceInfo(body).name ??
    ctx.i18n["com.myoxus.inactive-workspace"]();
  return {
    leading: <ActorAvatar body={body} />,
    message: (
      <Trans
        components={{
          1: <ActorEntity inactive={!hasActor} />,
          2: <WorkspaceEntity inactive={!hasWorkspace} />,
        }}
        i18nKey="com.myoxus.notification.invitation-review-declined"
        values={{ username, workspaceName }}
      />
    ),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderMemberApproved(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const hasActor = Boolean(body?.createdByUser);
  const hasWorkspace = Boolean(asRecord(body?.workspace));
  const username =
    extractActor(body).name ?? ctx.i18n["com.myoxus.inactive-member"]();
  const workspace = extractWorkspaceInfo(body);
  const workspaceName =
    workspace.name ?? ctx.i18n["com.myoxus.inactive-workspace"]();
  return {
    controls:
      hasWorkspace && workspace.id ? (
        <Group gap="xs">
          <Button
            onClick={() => {
              track.$.sidebar.notifications.clickNotification({
                button: "open",
                item: "button",
                type: NotificationType.MemberApproved,
              });
              ctx.navigate.jumpToPage(workspace.id!, "home");
              void ctx.markRead(notification.id);
            }}
            variant="secondary"
          >
            {ctx.i18n[
              "com.myoxus.notification.invitation-review-approved.open-workspace"
            ]()}
          </Button>
        </Group>
      ) : undefined,
    leading: <ActorAvatar body={body} />,
    message: (
      <Trans
        components={{
          1: <ActorEntity inactive={!hasActor} />,
          2: <WorkspaceEntity inactive={!hasWorkspace} />,
        }}
        i18nKey="com.myoxus.notification.invitation-review-approved"
        values={{ username, workspaceName }}
      />
    ),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function localizeWorkspaceRole(
  rawRole: string,
  i18n: ReturnType<typeof useI18n>,
): string {
  switch (rawRole) {
    case "Admin":
      return i18n["Admin"]();
    case "Collaborator":
      return i18n["Collaborator"]();
    case "Commenter":
      return i18n["Commenter"]();
    case "Manager":
      return i18n["Manager"]();
    case "Owner":
      return i18n["Owner"]();
    case "Reader":
      return i18n["Reader"]();
    default:
      return rawRole;
  }
}

function renderDocumentShared(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const actor = extractActor(body);
  const hasActor = Boolean(actor.name);
  const workspace = extractWorkspaceInfo(body);
  const hasWorkspace = Boolean(workspace.name);
  const doc = asRecord(body?.doc);
  const docId = nonEmptyString(doc?.id) ?? nonEmptyString(body?.docId);
  const docTitle = nonEmptyString(doc?.title) ?? nonEmptyString(body?.docTitle);
  const mode: DocModeValue = isDocMode(doc?.mode) ? doc.mode : "page";

  let message: ReactNode;
  if (docTitle && hasActor) {
    message = (
      <Trans
        components={{
          1: <ActorEntity />,
          2: <InlineDocumentTitle mode={mode} />,
        }}
        i18nKey="com.myoxus.notification.document-shared"
        values={{ docTitle, username: actor.name! }}
      />
    );
  } else if (docTitle) {
    message = (
      <Trans
        components={{
          1: <InlineDocumentTitle mode={mode} />,
        }}
        i18nKey="com.myoxus.notification.document-shared-system"
        values={{ docTitle }}
      />
    );
  } else if (hasActor && hasWorkspace) {
    message = (
      <Trans
        components={{
          1: <ActorEntity />,
          2: <WorkspaceEntity />,
        }}
        i18nKey="com.myoxus.notification.document-shared-workspace-by"
        values={{ username: actor.name!, workspaceName: workspace.name! }}
      />
    );
  } else if (hasWorkspace) {
    message = (
      <Trans
        components={{
          1: <WorkspaceEntity />,
        }}
        i18nKey="com.myoxus.notification.document-shared-workspace"
        values={{ workspaceName: workspace.name! }}
      />
    );
  } else {
    message = ctx.i18n["com.myoxus.notification.document-shared-generic"]();
  }

  const onActivate =
    workspace.id && docId
      ? () =>
          verifyAndOpenDocument(
            notification,
            {
              docId,
              docTitle: docTitle ?? ctx.i18n["Untitled"](),
              mode,
              workspaceId: workspace.id!,
            },
            ctx,
          )
      : workspace.id
        ? async () => {
            track.$.sidebar.notifications.clickNotification({
              item: "read",
              type: notification.type,
            });
            ctx.navigate.jumpToPage(workspace.id!, "home");
            void ctx.markRead(notification.id);
            return null;
          }
        : undefined;

  return {
    leading: hasActor ? (
      <ActorAvatar body={body} />
    ) : (
      <SystemGlyphBadge icon={<PageIcon />} />
    ),
    message,
    onActivate,
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderMemberRemoved(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const actor = extractActor(body);
  const hasActor = Boolean(actor.name);
  const workspace = extractWorkspaceInfo(body);
  const hasWorkspace = Boolean(workspace.name);
  const workspaceName =
    workspace.name ?? ctx.i18n["com.myoxus.inactive-workspace"]();

  return {
    leading: hasActor ? (
      <ActorAvatar body={body} />
    ) : (
      <SystemGlyphBadge icon={<CollaborationIcon />} />
    ),
    message: hasActor ? (
      <Trans
        components={{
          1: <ActorEntity />,
          2: <WorkspaceEntity inactive={!hasWorkspace} />,
        }}
        i18nKey="com.myoxus.notification.member-removed-by"
        values={{ username: actor.name!, workspaceName }}
      />
    ) : (
      <Trans
        components={{
          1: <WorkspaceEntity inactive={!hasWorkspace} />,
        }}
        i18nKey="com.myoxus.notification.member-removed"
        values={{ workspaceName }}
      />
    ),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

function renderRoleChanged(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const actor = extractActor(body);
  const hasActor = Boolean(actor.name);
  const workspace = extractWorkspaceInfo(body);
  const hasWorkspace = Boolean(workspace.name);
  const workspaceName =
    workspace.name ?? ctx.i18n["com.myoxus.inactive-workspace"]();
  const rawRole = nonEmptyString(body?.role);

  return renderWorkspaceMembersLink(notification, ctx, {
    leading: hasActor ? (
      <ActorAvatar body={body} />
    ) : (
      <SystemGlyphBadge icon={<CollaborationIcon />} />
    ),
    message: rawRole ? (
      <Trans
        components={{
          1: <WorkspaceEntity inactive={!hasWorkspace} />,
        }}
        i18nKey="com.myoxus.notification.role-changed"
        values={{
          role: localizeWorkspaceRole(rawRole, ctx.i18n),
          workspaceName,
        }}
      />
    ) : (
      <Trans
        components={{
          1: <WorkspaceEntity inactive={!hasWorkspace} />,
        }}
        i18nKey="com.myoxus.notification.role-changed-generic"
        values={{ workspaceName }}
      />
    ),
    workspaceId: workspace.id,
  });
}

function renderGeneral(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const actor = extractActor(body);
  const hasActor = Boolean(actor.name);
  const workspace = extractWorkspaceInfo(body);

  // Server outbox maps `admin_added` -> `member_added`, which GraphQL projects
  // as `NotificationType.General`.
  if (
    body?.notificationType === "member_added" ||
    body?.action === "admin_added"
  ) {
    const hasWorkspace = Boolean(workspace.name);
    const workspaceName =
      workspace.name ?? ctx.i18n["com.myoxus.inactive-workspace"]();
    return {
      leading: hasActor ? (
        <ActorAvatar body={body} />
      ) : (
        <SystemGlyphBadge icon={<CollaborationIcon />} />
      ),
      message: hasActor ? (
        <Trans
          components={{
            1: <ActorEntity />,
            2: <WorkspaceEntity inactive={!hasWorkspace} />,
          }}
          i18nKey="com.myoxus.notification.member-added-by"
          values={{ username: actor.name!, workspaceName }}
        />
      ) : (
        <Trans
          components={{
            1: <WorkspaceEntity inactive={!hasWorkspace} />,
          }}
          i18nKey="com.myoxus.notification.member-added"
          values={{ workspaceName }}
        />
      ),
      onActivate: workspace.id
        ? async () => {
            track.$.sidebar.notifications.clickNotification({
              item: "read",
              type: notification.type,
            });
            ctx.navigate.jumpToPage(workspace.id!, "home");
            void ctx.markRead(notification.id);
            return null;
          }
        : undefined,
      timestamp: relativeTimestamp(notification, ctx),
    };
  }

  const title = nonEmptyString(body?.title) ?? nonEmptyString(body?.subject);
  const detail =
    nonEmptyString(body?.message) ??
    nonEmptyString(body?.description) ??
    nonEmptyString(body?.summary) ??
    nonEmptyString(body?.text);

  if (title || detail) {
    return {
      leading: hasActor ? (
        <ActorAvatar body={body} />
      ) : (
        <SystemGlyphBadge icon={<NotificationIcon />} />
      ),
      message:
        title && detail && title !== detail ? (
          <>
            <strong>{title}</strong> — {detail}
          </>
        ) : (
          (title ?? detail)
        ),
      onActivate: workspace.id
        ? async () => {
            track.$.sidebar.notifications.clickNotification({
              item: "read",
              type: notification.type,
            });
            ctx.navigate.jumpToPage(workspace.id!, "home");
            void ctx.markRead(notification.id);
            return null;
          }
        : undefined,
      timestamp: relativeTimestamp(notification, ctx),
    };
  }

  // Never infer specialized notification intents from unrecognized General bodies.
  return unavailableDescriptor(notification, ctx);
}

function reviewAttentionSummary(
  i18n: ReturnType<typeof useI18n>,
  reasonCode: string | null,
  reviewEventKind: string | null,
): string | null {
  switch (reasonCode) {
    case "DOCUMENT_REVIEW_SOURCE_CHANGED":
      return i18n[
        "com.myoxus.database.review.reason-code.source-changed.title"
      ]();
    case "DOCUMENT_REVIEW_EXPIRED":
      return i18n["com.myoxus.database.review.reason-code.expired.title"]();
    case "DOCUMENT_REVIEW_TASK_REASSIGNED":
      return i18n[
        "com.myoxus.database.review.reason-code.task-reassigned.title"
      ]();
    case "DOCUMENT_REVIEW_TASK_COMPLETED_OUTSIDE_DECISION":
      return i18n[
        "com.myoxus.database.review.reason-code.task-completed-outside.title"
      ]();
    case "DOCUMENT_REVIEW_SOURCE_UNAVAILABLE":
      return i18n[
        "com.myoxus.database.review.reason-code.source-unavailable.title"
      ]();
    case "DOCUMENT_REVIEW_TASK_UNAVAILABLE":
      return i18n[
        "com.myoxus.database.review.reason-code.task-unavailable.title"
      ]();
    case "DOCUMENT_REVIEW_STOPPED":
      return i18n["com.myoxus.database.review.reason-code.stopped.title"]();
    default:
      if (reviewEventKind === "expired") {
        return i18n["com.myoxus.database.review.reason-code.expired.title"]();
      }
      return null;
  }
}

function renderDocumentReview(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const body = asRecord(notification.body);
  const target = parseDocumentTarget(body, ctx.i18n["Untitled"]());
  const workspaceId = extractWorkspaceInfo(body).id;
  const actor = extractActor(body);
  const actorName = nonEmptyString(actor.name);
  const deadlineRaw = nonEmptyString(body?.deadlineAt);
  const formattedDeadline =
    deadlineRaw && !Number.isNaN(Date.parse(deadlineRaw))
      ? ctx.formatters.formatDateTime(deadlineRaw)
      : null;
  const note = nonEmptyString(body?.note);
  const reasonCode = nonEmptyString(body?.reasonCode);
  const reviewEventKind = nonEmptyString(body?.reviewEventKind);

  const leading =
    notification.type === NotificationType.DocumentReviewApproved ? (
      <SystemGlyphBadge icon={<CheckCircleIcon />} />
    ) : notification.type === NotificationType.DocumentReviewChangesRequested ||
      notification.type === NotificationType.DocumentReviewAttentionRequired ? (
      <SystemGlyphBadge icon={<AlertTriangleIcon />} />
    ) : (
      <SystemGlyphBadge icon={<FileClockIcon />} />
    );

  if (!target) {
    if (
      notification.type === NotificationType.DocumentReviewAttentionRequired &&
      workspaceId
    ) {
      const summary = reviewAttentionSummary(
        ctx.i18n,
        reasonCode,
        reviewEventKind,
      );
      return {
        leading,
        message: (
          <>
            <span>
              {ctx.i18n[
                "com.myoxus.notification.document-review.attention-generic"
              ]()}
            </span>
            {summary ? (
              <MyoxusText
                component="span"
                tone="secondary"
                typographySlot="body-small"
                lineClamp={1}
              >
                {summary}
              </MyoxusText>
            ) : null}
          </>
        ),
        onActivate: async () => {
          track.$.sidebar.notifications.clickNotification({
            item: "read",
            type: notification.type,
          });
          ctx.navigate.jumpToDocumentReviews(workspaceId);
          void ctx.markRead(notification.id);
          return null;
        },
        timestamp: relativeTimestamp(notification, ctx),
      };
    }
    return unavailableDescriptor(
      notification,
      ctx,
      "com.myoxus.reference.target-unavailable",
      leading,
    );
  }

  let headline: ReactNode;
  let detail: string | null = null;
  switch (notification.type) {
    case NotificationType.DocumentReviewRequested:
      headline = actorName ? (
        <Trans
          components={{
            1: <ActorEntity />,
            2: <InlineDocumentTitle mode={target.mode} />,
          }}
          i18nKey="com.myoxus.notification.document-review.requested"
          values={{ docTitle: target.docTitle, username: actorName }}
        />
      ) : (
        <Trans
          components={{ 1: <InlineDocumentTitle mode={target.mode} /> }}
          i18nKey="com.myoxus.notification.document-review.requested-system"
          values={{ docTitle: target.docTitle }}
        />
      );
      detail =
        [
          formattedDeadline
            ? ctx.i18n["com.myoxus.notification.document-review.deadline-meta"](
                {
                  deadline: formattedDeadline,
                },
              )
            : null,
          note,
        ]
          .filter(Boolean)
          .join(" · ") || null;
      break;
    case NotificationType.DocumentReviewReminder:
      headline = formattedDeadline ? (
        <Trans
          components={{ 1: <InlineDocumentTitle mode={target.mode} /> }}
          i18nKey="com.myoxus.notification.document-review.reminder"
          values={{ deadline: formattedDeadline, docTitle: target.docTitle }}
        />
      ) : (
        <Trans
          components={{ 1: <InlineDocumentTitle mode={target.mode} /> }}
          i18nKey="com.myoxus.notification.document-review.reminder-no-deadline"
          values={{ docTitle: target.docTitle }}
        />
      );
      detail = note;
      break;
    case NotificationType.DocumentReviewApproved:
      headline = actorName ? (
        <Trans
          components={{
            1: <ActorEntity />,
            2: <InlineDocumentTitle mode={target.mode} />,
          }}
          i18nKey="com.myoxus.notification.document-review.approved"
          values={{ docTitle: target.docTitle, username: actorName }}
        />
      ) : (
        <Trans
          components={{ 1: <InlineDocumentTitle mode={target.mode} /> }}
          i18nKey="com.myoxus.notification.document-review.approved-system"
          values={{ docTitle: target.docTitle }}
        />
      );
      detail = note;
      break;
    case NotificationType.DocumentReviewChangesRequested:
      headline = actorName ? (
        <Trans
          components={{
            1: <ActorEntity />,
            2: <InlineDocumentTitle mode={target.mode} />,
          }}
          i18nKey="com.myoxus.notification.document-review.changes-requested"
          values={{ docTitle: target.docTitle, username: actorName }}
        />
      ) : (
        <Trans
          components={{ 1: <InlineDocumentTitle mode={target.mode} /> }}
          i18nKey="com.myoxus.notification.document-review.changes-requested-system"
          values={{ docTitle: target.docTitle }}
        />
      );
      detail = note;
      break;
    default:
      headline = (
        <Trans
          components={{ 1: <InlineDocumentTitle mode={target.mode} /> }}
          i18nKey="com.myoxus.notification.document-review.attention"
          values={{ docTitle: target.docTitle }}
        />
      );
      detail =
        reviewAttentionSummary(ctx.i18n, reasonCode, reviewEventKind) ?? note;
      break;
  }

  return {
    leading,
    message: detail ? (
      <>
        <span>{headline}</span>
        <MyoxusText
          component="span"
          tone="secondary"
          typographySlot="body-small"
          lineClamp={1}
        >
          {detail}
        </MyoxusText>
      </>
    ) : (
      headline
    ),
    onActivate: () => verifyAndOpenDocument(notification, target, ctx),
    timestamp: relativeTimestamp(notification, ctx),
  };
}

const renderUnsupported: NotificationRenderer = (notification, ctx) =>
  unavailableDescriptor(notification, ctx);

/**
 * Exhaustive declarative renderer registry covering all 26 server
 * `NotificationType` values.
 */
export const NOTIFICATION_RENDERERS: Record<
  NotificationType,
  NotificationRenderer
> = {
  [NotificationType.CalendarProtocolReady]: renderCalendarProtocolReady,
  [NotificationType.CalendarReminder]: renderCalendarReminder,
  [NotificationType.Comment]: renderCommentFactory(
    "com.myoxus.notification.comment",
  ),
  [NotificationType.CommentMention]: renderCommentFactory(
    "com.myoxus.notification.comment-mention",
  ),
  [NotificationType.CommentReply]: renderCommentFactory(
    "com.myoxus.notification.comment",
  ),
  [NotificationType.DatabaseRowAssigned]: renderDatabaseRowAssigned,
  [NotificationType.DatabaseRowReminder]: renderDatabaseRowReminder,
  [NotificationType.DatabaseTaskChanged]: renderDatabaseTaskChanged,
  [NotificationType.DocumentChanged]: renderDocumentChanged,
  [NotificationType.DocumentReviewApproved]: renderDocumentReview,
  [NotificationType.DocumentReviewAttentionRequired]: renderDocumentReview,
  [NotificationType.DocumentReviewChangesRequested]: renderDocumentReview,
  [NotificationType.DocumentReviewReminder]: renderDocumentReview,
  [NotificationType.DocumentReviewRequested]: renderDocumentReview,
  [NotificationType.DocumentShared]: renderDocumentShared,
  [NotificationType.General]: renderGeneral,
  [NotificationType.Invitation]: renderInvitation,
  [NotificationType.InvitationAccepted]: renderInvitationAccepted,
  [NotificationType.InvitationBlocked]: renderInvitationBlocked,
  [NotificationType.MemberApproval]: renderMemberApproval,
  [NotificationType.MemberApprovalDeclined]: renderMemberApprovalDeclined,
  [NotificationType.MemberApproved]: renderMemberApproved,
  [NotificationType.MemberRemoved]: renderMemberRemoved,
  [NotificationType.Mention]: renderMention,
  [NotificationType.RoleChanged]: renderRoleChanged,
  [NotificationType.WorkspaceContentMoved]: renderWorkspaceContentMoved,
};

export function resolveNotificationDescriptor(
  notification: Notification,
  ctx: NotificationRenderContext,
): RenderedNotificationDescriptor {
  const renderer =
    NOTIFICATION_RENDERERS[notification.type] ?? renderUnsupported;
  return renderer(notification, ctx);
}
