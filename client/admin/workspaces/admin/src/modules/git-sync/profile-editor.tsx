// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Central Admin authoring coordinator for one workspace Git Sync profile.
 *
 * Cron parsing, timezone validity, occurrence calculation, and effective
 * file-handling inheritance remain server-owned.
 */
import { getGitSyncProfileQuery } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { SettingsEmptyState, SettingsNotice, Stack } from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

import { AdminConfirmModal } from "../../components/shared/admin-confirm-modal";
import { useQuery } from "../../use-query";
import { ProfileForm } from "./profile-form";
import { ProfileReadOnly } from "./profile-readonly";
import {
  type AdminGitSyncProfile,
  type EditorLifecycle,
  formatScheduleOccurrence,
} from "./profile-types";

export { formatScheduleOccurrence };

export function GitSyncProfileEditor({
  workspaceId,
  onChanged,
  onDirtyChange,
  onBusyChange,
  onDiscard,
}: {
  workspaceId: string;
  onChanged: () => Promise<void>;
  onDiscard?: () => void;
} & EditorLifecycle) {
  const i18n = useI18n();
  const [editing, setEditing] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [pendingEdit, setPendingEdit] = useState(false);
  const [formVersion, setFormVersion] = useState(0);

  const reportDirty = useCallback(
    (value: boolean) => {
      setDirty(value);
      onDirtyChange?.(value);
    },
    [onDirtyChange],
  );

  const profileQuery = useQuery({
    query: getGitSyncProfileQuery,
    variables: { workspaceId },
  });
  const profile: AdminGitSyncProfile | null =
    profileQuery.data?.workspace?.gitSyncProfile ?? null;

  async function refresh() {
    await profileQuery.mutate();
    await onChanged();
    setEditing(false);
  }

  if (profileQuery.isLoading && !profileQuery.data) {
    return <SettingsEmptyState title={i18n.t("admin.common.loading")} />;
  }
  if (profileQuery.error && !profileQuery.data) {
    return (
      <SettingsNotice tone="error">
        {i18n.t("admin.git-sync.recovery.title")}
      </SettingsNotice>
    );
  }

  return (
    <Stack>
      {profileQuery.error ? (
        <SettingsNotice tone="error">
          {i18n.t("admin.git-sync.recovery.title")}
        </SettingsNotice>
      ) : null}
      {!profile ? (
        <ProfileForm
          key={formVersion}
          workspaceId={workspaceId}
          profile={null}
          onSaved={refresh}
          onDirtyChange={reportDirty}
          onBusyChange={onBusyChange}
          onCancel={() => {
            reportDirty(false);
            if (onDiscard) onDiscard();
            else setFormVersion((value) => value + 1);
          }}
        />
      ) : editing ? (
        <ProfileForm
          workspaceId={workspaceId}
          profile={profile}
          onCancel={() => {
            reportDirty(false);
            setEditing(false);
          }}
          onSaved={refresh}
          onDirtyChange={reportDirty}
          onBusyChange={onBusyChange}
        />
      ) : (
        <>
          <ProfileReadOnly
            profile={profile}
            workspaceId={workspaceId}
            onEdit={() => {
              if (dirty) setPendingEdit(true);
              else setEditing(true);
            }}
            onChanged={onChanged}
            onDirtyChange={reportDirty}
            onBusyChange={onBusyChange}
          />
          <AdminConfirmModal
            open={pendingEdit}
            onOpenChange={setPendingEdit}
            title={i18n.t("admin.unsaved.discard-title")}
            description={i18n.t("admin.unsaved.discard-description")}
            confirmText={i18n.t("admin.common.discard-changes")}
            onConfirm={() => {
              reportDirty(false);
              setPendingEdit(false);
              setEditing(true);
            }}
          />
        </>
      )}
    </Stack>
  );
}
