// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/** Journal agenda sidecard body. */
import { GuardService } from "@myoxus/core/modules/permissions";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import { SettingsNotice, Stack } from "@myoxus/ui-facade";
import { useEffect, useMemo } from "react";

import { EventSections } from "./event-sections";
import { useJournalToolState } from "./tool-state";

export function JournalAgendaToolBody() {
  const t = useI18n();
  const { readonly, selectedDate, view } = useJournalToolState();
  const guardService = useServiceOptional(GuardService);
  const canCreateDoc$ = useMemo(
    () => guardService?.can$("Workspace_CreateDoc") ?? null,
    [guardService],
  );
  const canCreateDoc = useLiveData(canCreateDoc$);
  useEffect(() => {
    guardService?.revalidateWorkspacePermissionIfMissing("Workspace_CreateDoc");
  }, [guardService]);
  const showReadonlyNotice =
    readonly || (guardService != null && canCreateDoc === false);

  return (
    <Stack
      data-myoxus-ui-role="journal-agenda-tool"
      data-testid="journal-agenda-tool"
    >
      {showReadonlyNotice ? (
        <SettingsNotice tone="info">
          {t["com.myoxus.no-permission"]()}
        </SettingsNotice>
      ) : null}
      <EventSections
        selectedDate={selectedDate}
        view={view}
        readonly={readonly}
      />
    </Stack>
  );
}
