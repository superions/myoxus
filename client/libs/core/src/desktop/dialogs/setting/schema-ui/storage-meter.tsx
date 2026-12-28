// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { WorkspaceQuotaService } from "@myoxus/core/modules/quota";
import {
  formatLocalizedByteSize,
  formatStorageQuotaLimit,
} from "@myoxus/core/modules/quota/utils/quota-display";
import { UserQuotaService } from "@myoxus/core/modules/server";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import {
  ErrorMessage,
  Group,
  MyoxusText,
  Progress,
  Skeleton,
  Stack,
} from "@myoxus/ui-facade";
import { useEffect } from "react";

export interface StorageMeterProps {
  readonly usedLabel: string | null;
  readonly maxLabel: string | null;
  readonly percent: number | null;
  readonly loading?: boolean;
  readonly error?: boolean;
  readonly testId?: string;
}

/**
 * Technical storage utilization gauge over `@myoxus/ui-facade` `Progress`.
 * Pure capacity indicator for server-managed accounts and workspaces; no
 * billing, seat-plan, or monetization mechanics.
 */
export function StorageMeter({
  usedLabel,
  maxLabel,
  percent,
  loading,
  error,
  testId,
}: StorageMeterProps) {
  const t = useI18n();

  if (loading && usedLabel === null) {
    return (
      <Stack gap="xs" data-testid={testId}>
        <Skeleton height="1rem" width="45%" />
        <Skeleton height="0.5rem" width="100%" />
      </Stack>
    );
  }

  if (usedLabel === null && error) {
    return (
      <ErrorMessage data-testid={testId}>
        {t["com.myoxus.settings.common.load-error"]()}
      </ErrorMessage>
    );
  }

  const resolvedUsed =
    usedLabel ?? t["com.myoxus.sidebar.common.not-available"]();
  const resolvedMax = maxLabel ?? t["com.myoxus.storage.unlimited"]();
  const boundedPercent =
    percent === null ? null : Math.max(0, Math.min(100, Math.round(percent)));

  return (
    <Stack gap="xs" data-testid={testId}>
      <Group justify="space-between" align="center">
        <MyoxusText typographySlot="body-small" tone="secondary">
          {t["com.myoxus.storage.used.hint"]()}
        </MyoxusText>
        <MyoxusText typographySlot="body-small" tone="primary">
          {`${resolvedUsed} / ${resolvedMax}`}
        </MyoxusText>
      </Group>
      {boundedPercent !== null ? (
        <Progress
          value={boundedPercent}
          showValueLabel={false}
          tone={boundedPercent > 80 ? "error" : "default"}
          ariaLabel={t["com.myoxus.storage.used.hint"]()}
        />
      ) : null}
    </Stack>
  );
}

/** Server-backed technical storage meter for the authenticated user account. */
export function AccountStorageMeter() {
  const t = useI18n();
  const quota = useService(UserQuotaService).quota;
  const usedBytes = useLiveData(quota.used$);
  const maxBytes = useLiveData(quota.max$);
  const usedFallback = useLiveData(quota.usedFormatted$);
  const maxFallback = useLiveData(quota.maxFormatted$);
  const percent = useLiveData(quota.percent$);
  const loading = useLiveData(quota.isRevalidating$);
  const error = Boolean(useLiveData(quota.error$));

  useEffect(() => {
    quota.revalidate();
  }, [quota]);

  const usedLabel =
    usedBytes !== null && usedBytes !== undefined
      ? formatLocalizedByteSize(usedBytes, t.language)
      : usedFallback;
  const maxLabel =
    maxBytes !== null && maxBytes !== undefined
      ? formatStorageQuotaLimit(maxBytes, t.language)
      : maxFallback;

  return (
    <StorageMeter
      usedLabel={usedLabel}
      maxLabel={maxLabel}
      percent={percent}
      loading={loading}
      error={error}
      testId="account-storage-meter"
    />
  );
}

/** Server-backed technical storage meter for the active workspace. */
export function WorkspaceStorageMeter() {
  const t = useI18n();
  const quota = useService(WorkspaceQuotaService).quota;
  const usedBytes = useLiveData(quota.used$);
  const maxBytes = useLiveData(quota.max$);
  const usedFallback = useLiveData(quota.usedFormatted$);
  const maxFallback = useLiveData(quota.maxFormatted$);
  const percent = useLiveData(quota.percent$);
  const loading = useLiveData(quota.isRevalidating$);
  const error = Boolean(useLiveData(quota.error$));

  useEffect(() => {
    quota.revalidate();
  }, [quota]);

  const usedLabel =
    usedBytes !== null && usedBytes !== undefined
      ? formatLocalizedByteSize(usedBytes, t.language)
      : usedFallback;
  const maxLabel =
    maxBytes !== null && maxBytes !== undefined
      ? formatStorageQuotaLimit(maxBytes, t.language)
      : maxFallback;

  return (
    <StorageMeter
      usedLabel={usedLabel}
      maxLabel={maxLabel}
      percent={percent}
      loading={loading}
      error={error}
      testId="workspace-storage-meter"
    />
  );
}
