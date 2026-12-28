// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Admin dashboard page — operator console.
 *
 * The data contract is intentionally one GraphQL surface (`adminDashboard`):
 * runtime counters, queues, security, cache and product activity are composed
 * server-side so the Admin UI does not parse Prometheus text or fan out across
 * unrelated API roots.
 */
import { useQuery } from "@myoxus/admin/use-query";
import { adminDashboardQuery } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { ROUTES } from "@myoxus/routes";
import { AreaChart, type AreaChartProps } from "@myoxus/ui-facade/charts";
import {
  Box,
  Button,
  DashboardChartAxis,
  DashboardChartFrame,
  DashboardSignalBar,
  DashboardSignalLabels,
  DashboardSkeletonCard,
  DashboardSkeletonHero,
  Group,
  InlineLink,
  MetricCard,
  MetricValue,
  MyoxusSegmentedControl,
  NavigationLink,
  RingProgress,
  SimpleGrid,
  SettingsEmptyState,
  SettingsHeadingGroup,
  SettingsSectionHeading,
  SettingsSectionDescription,
  SettingsNotice,
  SettingsStatusText,
  SettingsToolbar,
  Stack,
  StatusDot,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
  Text,
} from "@myoxus/ui-facade";
import { type ReactNode, Suspense, useMemo, useState } from "react";
import { Link } from "react-router";

import { useMutateQueryResource } from "../../use-mutation";
import { AdminPageFrame, AdminPageScroll } from "../admin-shell";
import { OperationalReadinessNotice } from "../operational-readiness-notice";
import {
  formatAdminBytes,
  formatAdminDuration,
} from "../../utils/locale-format";
import {
  dashboardOverviewSchema,
  dashboardSharedLinksSchema,
  type DashboardModel,
  type DashboardSharedLinksModel,
} from "./dashboard-data";

const DASHBOARD_REFRESH_MS = 10_000;
type Tone = "neutral" | "success" | "warning" | "error" | "info";

const DASHBOARD_STATUS_LABEL_KEYS = {
  neutral: "admin.dashboard.status.neutral",
  success: "admin.dashboard.status.success",
  warning: "admin.dashboard.status.warning",
  error: "admin.dashboard.status.error",
  info: "admin.dashboard.status.info",
} as const;

function DashboardStatusDot({ tone, label }: { tone: Tone; label: ReactNode }) {
  return <StatusDot tone={tone} label={label} />;
}

const adminDashboardOverviewQuery: typeof adminDashboardQuery = {
  ...adminDashboardQuery,
  query: `query adminDashboard($input: AdminDashboardInput) {
  admin {
    adminDashboard(input: $input) {
      syncActiveUsers
      syncActiveUsersTimeline { minute activeUsers }
      syncWindow { from to timezone bucket requestedSize effectiveSize }
      copilotConversations
      workspaceStorageBytes
      blobStorageBytes
      workspaceStorageHistory { date value }
      blobStorageHistory { date value }
      storageWindow { from to timezone bucket requestedSize effectiveSize }
      topSharedLinksWindow { from to timezone bucket requestedSize effectiveSize }
      runtime {
        processUptimeSeconds
        requestsTotal
        requestsErrorTotal
        requestErrorRate
        requestThroughputRps
        requestLatencyAvgMs
        requestLatencyMaxMs
      }
      queueSummary {
        pendingReadyTotal
        failedTotal
        queues { queue pendingReady failed deadLetter queueLagSeconds }
      }
      metricsPipeline {
        enabled
        prometheusEnabled
        persistenceEnabled
        activeSeries
        persisted24H
        dailyRollups7D
        lastFlushAt
        lastFlushCount
        flushIntervalSeconds
        offeredTotal
        acceptedTotal
        rejectedDisabledTotal
        cardinalityDropsTotal
      }
      telemetryPipeline {
        enabled
        hotBufferLen
        persisted24H
        dailyRollups7D
        lastFlushAt
        lastFlushCount
        offeredTotal
        acceptedTotal
        rejectedTotal
        bufferOverflowTotal
        dedupeHitRate
      }
      captcha {
        enabled
        hmacKeyConfigured
        verifiedTotal
        rejectedTotal
        honeypotTotal
      }
      dbPool { active idle max userCount workspaceCount }
      cacheMetrics {
        name
        hitsTotal
        missesTotal
        hitRate
        invalidationsLocalTotal
        invalidationsRemoteTotal
        entryCount
      }
      generatedAt
    }
  }
}`,
};

const adminDashboardTopSharedLinksQuery: typeof adminDashboardQuery = {
  ...adminDashboardQuery,
  query: `query adminDashboard($input: AdminDashboardInput) {
  admin {
    adminDashboard(input: $input) {
      topSharedLinks {
        workspaceId
        docId
        title
        shareUrl
        publishedAt
        views
        uniqueViews
        guestViews
        lastAccessedAt
      }
      topSharedLinksWindow { from to timezone bucket requestedSize effectiveSize }
    }
  }
}`,
};

function createDashboardFormatters(language: string) {
  return {
    int: new Intl.NumberFormat(language, { maximumFractionDigits: 0 }),
    compact: new Intl.NumberFormat(language, {
      notation: "compact",
      maximumFractionDigits: 1,
    }),
    percent: new Intl.NumberFormat(language, {
      style: "percent",
      maximumFractionDigits: 1,
    }),
    decimal: new Intl.NumberFormat(language, {
      maximumFractionDigits: 2,
    }),
    utcDateTime: new Intl.DateTimeFormat(language, {
      timeZone: "UTC",
      year: "numeric",
      month: "numeric",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false,
    }),
    utcDate: new Intl.DateTimeFormat(language, {
      timeZone: "UTC",
      year: "numeric",
      month: "numeric",
      day: "numeric",
    }),
  };
}

type DashboardFormatters = ReturnType<typeof createDashboardFormatters>;

const STORAGE_DAY_OPTIONS = [7, 14, 30, 60, 90] as const;
const SYNC_HOUR_OPTIONS = [1, 6, 12, 24, 48, 72] as const;
const SHARED_DAY_OPTIONS = [7, 14, 28, 60, 90] as const;

type TrendPoint = {
  x: number;
  label: string;
  primary?: number;
  secondary?: number;
};

type MetricItem = {
  label: string;
  value: ReactNode;
  hint?: string;
  tone?: Tone;
};

function formatDateTime(formatters: DashboardFormatters, value: string) {
  return formatters.utcDateTime.format(new Date(value));
}

function formatDate(formatters: DashboardFormatters, value: string) {
  return formatters.utcDate.format(new Date(value));
}

function formatMetricNumber(
  formatters: DashboardFormatters,
  value: number | null | undefined,
) {
  if (value === null || value === undefined) return "—";
  return formatters.int.format(value);
}

function formatMs(formatters: DashboardFormatters, value: number) {
  return `${formatters.decimal.format(value)}\u00a0ms`;
}

function downsample<T>(items: T[], maxPoints: number) {
  if (items.length <= maxPoints) return items;
  const step = Math.ceil(items.length / maxPoints);
  return items.filter(
    (_, index) => index % step === 0 || index === items.length - 1,
  );
}

function toIndexedTrendPoints<T extends Omit<TrendPoint, "x">>(points: T[]) {
  return points.map((point, index) => ({ ...point, x: index }));
}

function chooseUptimeTone(uptimeSeconds: number): Tone {
  return uptimeSeconds > 0 ? "success" : "warning";
}

function chooseErrorRateTone(errorRate: number): Tone {
  if (errorRate >= 0.05) return "error";
  if (errorRate >= 0.01) return "warning";
  return "success";
}

function chooseAvgLatencyTone(avgLatencyMs: number): Tone {
  if (avgLatencyMs >= 5000) return "error";
  if (avgLatencyMs >= 1000) return "warning";
  return "info";
}

function chooseMetricsTone(pipeline: DashboardModel["metricsPipeline"]): Tone {
  if (!pipeline.enabled) return "neutral";
  if (pipeline.cardinalityDropsTotal > 0) return "error";
  if (!pipeline.lastFlushAt) return "warning";
  const ageSeconds = Math.max(
    0,
    (Date.now() - new Date(pipeline.lastFlushAt).getTime()) / 1000,
  );
  return ageSeconds > pipeline.flushIntervalSeconds * 3 ? "warning" : "success";
}

function chooseTelemetryTone(
  pipeline: DashboardModel["telemetryPipeline"],
): Tone {
  if (!pipeline.enabled) return "neutral";
  if (
    pipeline.bufferOverflowTotal > 0 ||
    pipeline.rejectedTotal > pipeline.acceptedTotal
  ) {
    return "error";
  }
  if (pipeline.rejectedTotal > 0 || pipeline.hotBufferLen > 0) return "warning";
  return "success";
}

function chooseSecurityTone(captcha: DashboardModel["captcha"]): Tone {
  if (!captcha.enabled) return "neutral";
  if (!captcha.hmacKeyConfigured || captcha.honeypotTotal > 0) return "error";
  if (captcha.rejectedTotal > 0) return "warning";
  return "success";
}

function TrendChart({
  ariaLabel,
  points,
  primaryLabel,
  primaryFormatter,
  secondaryLabel,
  start,
  end,
}: {
  ariaLabel: string;
  points: TrendPoint[];
  primaryLabel: string;
  primaryFormatter: (value: number) => string;
  secondaryLabel?: string;
  start: string;
  end: string;
}) {
  const i18n = useI18n();
  if (points.length === 0) {
    return (
      <Stack>
        <SettingsEmptyState title={i18n.t("admin.dashboard.no-data")} />
        <DashboardChartAxis start={start} end={end} />
      </Stack>
    );
  }

  const hasSecondary =
    Boolean(secondaryLabel) &&
    points.some((point) => typeof point.secondary === "number");
  const series: AreaChartProps["series"] = [
    {
      name: "primary",
      label: primaryLabel,
      color: "myoxus-text-primary.6",
    },
    ...(hasSecondary
      ? [
          {
            name: "secondary",
            label: secondaryLabel,
            color: "myoxusInfo.6",
            strokeDasharray: "6 4",
          },
        ]
      : []),
  ];

  return (
    <Stack>
      <DashboardChartFrame aria-label={ariaLabel} role="img">
        <AreaChart
          h="100%"
          data={points}
          dataKey="label"
          series={series}
          curveType="monotone"
          withLegend={hasSecondary}
          withXAxis={false}
          withYAxis
          gridAxis="x"
          strokeDasharray="3 4"
          strokeWidth={2}
          fillOpacity={0.12}
          withDots={points.length === 1}
          dotProps={{ r: 3 }}
          activeDotProps={{ r: 4 }}
          connectNulls={false}
          valueFormatter={primaryFormatter}
          yAxisProps={{
            width: 72,
            allowDecimals: false,
            tickFormatter: primaryFormatter,
            domain: [0, (max: number) => (max <= 0 ? 1 : Math.ceil(max * 1.1))],
          }}
          areaProps={{
            isAnimationActive: false,
          }}
        />
      </DashboardChartFrame>
      <DashboardChartAxis start={start} end={end} />
    </Stack>
  );
}

function SignalBarChart({
  ariaLabel,
  items,
}: {
  ariaLabel: string;
  items: {
    label: string;
    value: number;
    max: number;
    tone: Tone;
    valueLabel: string;
  }[];
}) {
  return (
    <Stack role="img" aria-label={ariaLabel}>
      {items.map((item) => (
        <Stack key={item.label}>
          <DashboardSignalLabels label={item.label} value={item.valueLabel} />
          <DashboardSignalBar
            aria-label={`${item.label}: ${item.valueLabel}`}
            value={item.value}
            max={item.max}
            tone={item.tone}
          />
        </Stack>
      ))}
    </Stack>
  );
}

function DashboardPageSkeleton() {
  const i18n = useI18n();
  return (
    <AdminPageFrame
      title={i18n.t("admin.dashboard.title")}
      routeAnchor="admin-route-dashboard"
    >
      <AdminPageScroll>
        <Stack>
          <DashboardSkeletonHero />
          <SimpleGrid cols={{ base: 1, lg: 2 }}>
            <DashboardSkeletonCard />
            <DashboardSkeletonCard />
            <DashboardSkeletonCard />
            <DashboardSkeletonCard />
          </SimpleGrid>
        </Stack>
      </AdminPageScroll>
    </AdminPageFrame>
  );
}

function TopSharedLinksSection({
  sharedLinkWindowDays,
  onWindowDaysChange,
}: {
  sharedLinkWindowDays: number;
  onWindowDaysChange: (days: number) => void;
}) {
  const variables = useMemo(
    () => ({ input: { sharedLinkWindowDays, timezone: "UTC" } }),
    [sharedLinkWindowDays],
  );
  const { data, error, isLoading, isValidating, mutate } = useQuery(
    { query: adminDashboardTopSharedLinksQuery, variables },
    {
      keepPreviousData: true,
      revalidateOnFocus: false,
      revalidateIfStale: true,
      revalidateOnReconnect: true,
      refreshInterval: DASHBOARD_REFRESH_MS,
    },
  );
  const i18n = useI18n();
  const formatters = useMemo(
    () => createDashboardFormatters(i18n.language),
    [i18n.language],
  );
  const result = useMemo(
    () => dashboardSharedLinksSchema.safeParse(data?.admin?.adminDashboard),
    [data],
  );
  const [lastResponse, setLastResponse] = useState<DashboardSharedLinksModel>();
  const [retryFailed, setRetryFailed] = useState(false);
  if (result.success && lastResponse !== result.data) {
    setLastResponse(result.data);
    setRetryFailed(false);
  }
  const dashboard = result.success ? result.data : lastResponse;
  const failed = Boolean(error || retryFailed);
  const incomplete = !result.success && data !== undefined;
  const retry = async () => {
    setRetryFailed(false);
    try {
      await mutate();
    } catch {
      setRetryFailed(true);
    }
  };
  if (!dashboard) {
    return !failed && !incomplete && (isLoading || isValidating) ? (
      <DashboardSkeletonCard />
    ) : (
      <SettingsNotice
        tone="error"
        role="alert"
        title={i18n.t("admin.dashboard.top-shared-links")}
      >
        {i18n.t(
          incomplete
            ? "admin.dashboard.data-incomplete"
            : "admin.dashboard.data-unavailable",
        )}
        <Group>
          <Button
            type="button"
            onClick={() => void retry()}
            disabled={isValidating}
          >
            {i18n.t("admin.error.retry")}
          </Button>
        </Group>
      </SettingsNotice>
    );
  }
  const topSharedLinks = dashboard.topSharedLinks;
  const topSharedLinksWindow = dashboard.topSharedLinksWindow;

  return (
    <Stack component="section">
      <Group justify="space-between" align="flex-start">
        <SettingsHeadingGroup>
          <SettingsSectionHeading>
            {i18n.t("admin.dashboard.top-shared-links")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.dashboard.top-links-description", {
              count: topSharedLinks.length,
              days: topSharedLinksWindow.effectiveSize,
            })}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>
        <Group align="center" wrap="wrap">
          <MyoxusSegmentedControl
            layout="inline"
            testId="shared-link-window"
            aria-label={i18n.t("admin.dashboard.shared-link-window")}
            value={String(sharedLinkWindowDays)}
            onChange={(next) => onWindowDaysChange(Number(next))}
            data={SHARED_DAY_OPTIONS.map((option) => ({
              value: String(option),
              label: i18n.t("admin.dashboard.window-days-short", {
                count: option,
              }),
              testId: `shared-link-window-${option}`,
            }))}
          />
          <DashboardStatusDot
            tone="warning"
            label={i18n.t("admin.dashboard.cluster.product")}
          />
        </Group>
      </Group>
      {failed || incomplete || isValidating ? (
        <SettingsNotice
          tone={failed || incomplete ? "warning" : "neutral"}
          role="status"
        >
          {i18n.t(
            incomplete
              ? "admin.dashboard.data-incomplete"
              : failed
                ? "admin.dashboard.data-stale"
                : "admin.dashboard.refreshing",
          )}
          {failed || incomplete ? (
            <Group>
              <Button
                type="button"
                onClick={() => void retry()}
                disabled={isValidating}
              >
                {i18n.t("admin.error.retry")}
              </Button>
            </Group>
          ) : null}
        </SettingsNotice>
      ) : null}
      {topSharedLinksWindow.effectiveSize !== sharedLinkWindowDays ? (
        <SettingsStatusText>
          {i18n.t("admin.dashboard.server-day-window", {
            size: topSharedLinksWindow.effectiveSize,
            requested: sharedLinkWindowDays,
          })}
        </SettingsStatusText>
      ) : null}
      {topSharedLinks.length === 0 ? (
        <Stack>
          <SettingsEmptyState
            title={i18n.t("admin.dashboard.no-shared-links")}
            description={i18n.t("admin.dashboard.no-shared-links-hint")}
          />
          <NavigationLink
            component={Link}
            to={ROUTES.admin.workspaces}
            label={i18n.t("admin.dashboard.go-to-workspaces")}
          />
        </Stack>
      ) : (
        <TableScrollContainer>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>
                  {i18n.t("admin.dashboard.table.document")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.dashboard.table.workspace")}
                </TableHead>
                <TableHead ta="right">
                  {i18n.t("admin.dashboard.table.views")}
                </TableHead>
                <TableHead ta="right">
                  {i18n.t("admin.dashboard.table.unique")}
                </TableHead>
                <TableHead ta="right">
                  {i18n.t("admin.dashboard.table.guest")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.dashboard.table.last-accessed")}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {topSharedLinks.map((link) => (
                <TableRow key={`${link.workspaceId}-${link.docId}`}>
                  <TableCell>
                    <InlineLink
                      href={link.shareUrl}
                      target="_blank"
                      rel="noreferrer"
                    >
                      {link.title || link.docId}
                    </InlineLink>
                  </TableCell>
                  <TableCell mono muted>
                    {link.workspaceId}
                  </TableCell>
                  <TableCell ta="right" tabular>
                    {formatters.compact.format(link.views)}
                  </TableCell>
                  <TableCell ta="right" tabular>
                    {formatters.compact.format(link.uniqueViews)}
                  </TableCell>
                  <TableCell ta="right" tabular>
                    {formatters.compact.format(link.guestViews)}
                  </TableCell>
                  <TableCell>
                    {link.lastAccessedAt
                      ? formatDateTime(formatters, link.lastAccessedAt)
                      : "—"}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableScrollContainer>
      )}
      <DashboardChartAxis
        start={formatDate(formatters, topSharedLinksWindow.from)}
        end={formatDate(formatters, topSharedLinksWindow.to)}
      />
    </Stack>
  );
}

function DashboardPageContent() {
  const i18n = useI18n();
  const formatters = useMemo(
    () => createDashboardFormatters(i18n.language),
    [i18n.language],
  );
  const [storageHistoryDays, setStorageHistoryDays] = useState<number>(30);
  const [syncHistoryHours, setSyncHistoryHours] = useState<number>(48);
  const [sharedLinkWindowDays, setSharedLinkWindowDays] = useState<number>(28);
  const shouldShowTopSharedLinks = !environment.isSelfHosted;
  const revalidateQueryResource = useMutateQueryResource();

  const variables = useMemo(
    () => ({
      input: {
        storageHistoryDays,
        syncHistoryHours,
        sharedLinkWindowDays,
        timezone: "UTC",
      },
    }),
    [sharedLinkWindowDays, storageHistoryDays, syncHistoryHours],
  );

  const { data, error, isLoading, isValidating } = useQuery(
    { query: adminDashboardOverviewQuery, variables },
    {
      keepPreviousData: true,
      revalidateOnFocus: false,
      revalidateIfStale: true,
      revalidateOnReconnect: true,
      refreshInterval: DASHBOARD_REFRESH_MS,
    },
  );

  const result = useMemo(
    () => dashboardOverviewSchema.safeParse(data?.admin?.adminDashboard),
    [data],
  );
  const [lastResponse, setLastResponse] = useState<DashboardModel>();
  const [refreshFailed, setRefreshFailed] = useState(false);
  // A failed or incomplete poll keeps the last complete server projection,
  // including its original windows and timestamp. Never merge in zero defaults.
  if (result.success && lastResponse !== result.data) {
    setLastResponse(result.data);
    setRefreshFailed(false);
  }
  const dashboard = result.success ? result.data : lastResponse;
  const failed = Boolean(error || refreshFailed);
  const incomplete = !result.success && data !== undefined;
  const refresh = async () => {
    setRefreshFailed(false);
    try {
      await revalidateQueryResource(
        adminDashboardOverviewQuery,
        (cachedVariables) =>
          JSON.stringify(cachedVariables) === JSON.stringify(variables) ||
          (shouldShowTopSharedLinks &&
            JSON.stringify(cachedVariables) ===
              JSON.stringify({
                input: { sharedLinkWindowDays, timezone: "UTC" },
              })),
      );
    } catch {
      setRefreshFailed(true);
    }
  };
  if (!dashboard) {
    if (!failed && !incomplete && (isLoading || isValidating))
      return <DashboardPageSkeleton />;
    return (
      <AdminPageFrame
        title={i18n.t("admin.dashboard.title")}
        routeAnchor="admin-route-dashboard"
      >
        <AdminPageScroll>
          <Stack>
            <OperationalReadinessNotice />
            <SettingsNotice
              tone="error"
              role="alert"
              data-testid="dashboard-data-error"
            >
              {i18n.t(
                incomplete
                  ? "admin.dashboard.data-incomplete"
                  : "admin.dashboard.data-unavailable",
              )}
              <Group>
                <Button
                  type="button"
                  onClick={() => void refresh()}
                  disabled={isValidating}
                >
                  {i18n.t("admin.error.retry")}
                </Button>
              </Group>
            </SettingsNotice>
          </Stack>
        </AdminPageScroll>
      </AdminPageFrame>
    );
  }
  return (
    <DashboardOverview
      dashboard={dashboard}
      formatters={formatters}
      isValidating={isValidating}
      refresh={refresh}
      storageHistoryDays={storageHistoryDays}
      setStorageHistoryDays={setStorageHistoryDays}
      syncHistoryHours={syncHistoryHours}
      setSyncHistoryHours={setSyncHistoryHours}
      sharedLinkWindowDays={sharedLinkWindowDays}
      setSharedLinkWindowDays={setSharedLinkWindowDays}
      shouldShowTopSharedLinks={shouldShowTopSharedLinks}
      dataNotice={
        failed || incomplete || isValidating ? (
          <SettingsNotice
            tone={failed || incomplete ? "warning" : "neutral"}
            role="status"
            data-testid="dashboard-data-status"
          >
            {i18n.t(
              incomplete
                ? "admin.dashboard.data-incomplete"
                : failed
                  ? "admin.dashboard.data-stale"
                  : "admin.dashboard.refreshing",
            )}
            {failed || incomplete ? (
              <Group>
                <Button
                  type="button"
                  onClick={() => void refresh()}
                  disabled={isValidating}
                >
                  {i18n.t("admin.error.retry")}
                </Button>
              </Group>
            ) : null}
          </SettingsNotice>
        ) : null
      }
    />
  );
}

function DashboardOverview({
  dashboard,
  formatters,
  isValidating,
  refresh,
  storageHistoryDays,
  setStorageHistoryDays,
  syncHistoryHours,
  setSyncHistoryHours,
  sharedLinkWindowDays,
  setSharedLinkWindowDays,
  shouldShowTopSharedLinks,
  dataNotice,
}: {
  dashboard: DashboardModel;
  formatters: DashboardFormatters;
  isValidating: boolean;
  refresh: () => Promise<void>;
  storageHistoryDays: number;
  setStorageHistoryDays: (value: number) => void;
  syncHistoryHours: number;
  setSyncHistoryHours: (value: number) => void;
  sharedLinkWindowDays: number;
  setSharedLinkWindowDays: (value: number) => void;
  shouldShowTopSharedLinks: boolean;
  dataNotice: ReactNode;
}) {
  const i18n = useI18n();
  // TimeWindow sizes use their bucket unit: the sync resolver returns minutes.
  const syncWindowHours = dashboard.syncWindow.effectiveSize / 60;
  const uptimeTone = chooseUptimeTone(dashboard.runtime.processUptimeSeconds);
  const errorRateTone = chooseErrorRateTone(dashboard.runtime.requestErrorRate);
  const avgLatencyTone = chooseAvgLatencyTone(
    dashboard.runtime.requestLatencyAvgMs,
  );
  const backlogTone: Tone =
    dashboard.queueSummary.pendingReadyTotal > 0 ? "warning" : "success";
  const failedJobsTone: Tone =
    dashboard.queueSummary.failedTotal > 0 ? "error" : "success";
  const metricsTone = chooseMetricsTone(dashboard.metricsPipeline);
  const telemetryTone = chooseTelemetryTone(dashboard.telemetryPipeline);
  const securityTone = chooseSecurityTone(dashboard.captcha);
  const totalStorageBytes =
    dashboard.workspaceStorageBytes + dashboard.blobStorageBytes;
  const cacheLookups = dashboard.cacheMetrics.reduce(
    (sum, cache) => sum + cache.hitsTotal + cache.missesTotal,
    0,
  );
  const cacheHitRate =
    cacheLookups === 0
      ? 0
      : dashboard.cacheMetrics.reduce(
          (sum, cache) => sum + cache.hitsTotal,
          0,
        ) / cacheLookups;
  const dbPoolRatio =
    dashboard.dbPool && dashboard.dbPool.max > 0
      ? dashboard.dbPool.active / dashboard.dbPool.max
      : 0;
  const capacityTone: Tone =
    dbPoolRatio > 0.85 ? "error" : dbPoolRatio > 0.65 ? "warning" : "success";

  const syncPoints = useMemo(
    () =>
      toIndexedTrendPoints(
        downsample(
          dashboard.syncActiveUsersTimeline.map((point) => ({
            label: formatDateTime(formatters, point.minute),
            primary: point.activeUsers,
          })),
          96,
        ),
      ),
    [dashboard.syncActiveUsersTimeline, formatters],
  );
  const storagePoints = useMemo(() => {
    const workspace = new Map(
      dashboard.workspaceStorageHistory.map((point) => [
        Date.parse(point.date),
        point.value,
      ]),
    );
    const blobs = new Map(
      dashboard.blobStorageHistory.map((point) => [
        Date.parse(point.date),
        point.value,
      ]),
    );
    // Series can have different dates. Match their timestamps and keep gaps;
    // array positions and zero substitution would invent storage measurements.
    const dates = [...new Set([...workspace.keys(), ...blobs.keys()])].sort(
      (a, b) => a - b,
    );
    return toIndexedTrendPoints(
      downsample(
        dates.map((date) => ({
          label: formatDate(formatters, new Date(date).toISOString()),
          primary: workspace.get(date),
          secondary: blobs.get(date),
        })),
        60,
      ),
    );
  }, [
    dashboard.blobStorageHistory,
    dashboard.workspaceStorageHistory,
    formatters,
  ]);
  const runtimeThroughputScale = Math.max(
    1,
    dashboard.runtime.requestThroughputRps,
  );
  const runtimeLatencyScale = Math.max(
    1000,
    dashboard.runtime.requestLatencyAvgMs,
    dashboard.runtime.requestLatencyMaxMs,
  );
  const dbPoolMax = Math.max(1, dashboard.dbPool?.max ?? 0);
  const dbPoolActivePercent = dashboard.dbPool
    ? Math.min(100, Math.round((dashboard.dbPool.active / dbPoolMax) * 100))
    : 0;
  const dbPoolIdlePercent = dashboard.dbPool
    ? Math.min(
        100 - dbPoolActivePercent,
        Math.round((dashboard.dbPool.idle / dbPoolMax) * 100),
      )
    : 0;
  const dbPoolActiveColor =
    capacityTone === "error"
      ? "myoxusError"
      : capacityTone === "warning"
        ? "myoxusWarning"
        : "myoxusSuccess";

  const clusters: {
    title: string;
    description: string;
    to: string;
    items: MetricItem[];
  }[] = [
    {
      title: i18n.t("admin.dashboard.cluster.health"),
      description: i18n.t("admin.dashboard.cluster.health-description"),
      to: ROUTES.admin.performance,
      items: [
        {
          label: i18n.t("admin.dashboard.metric.uptime"),
          value: formatAdminDuration(
            i18n.language,
            dashboard.runtime.processUptimeSeconds,
          ),
          hint: i18n.t("admin.dashboard.metric.uptime-hint"),
          tone: uptimeTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.error-rate"),
          value: formatters.percent.format(dashboard.runtime.requestErrorRate),
          hint: `${formatMetricNumber(formatters, dashboard.runtime.requestsErrorTotal)} / ${formatMetricNumber(formatters, dashboard.runtime.requestsTotal)}`,
          tone: errorRateTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.rps"),
          value: formatters.decimal.format(
            dashboard.runtime.requestThroughputRps,
          ),
          hint: i18n.t("admin.dashboard.metric.rps-hint"),
        },
        {
          label: i18n.t("admin.dashboard.metric.latency"),
          value: formatMs(formatters, dashboard.runtime.requestLatencyAvgMs),
          hint: i18n.t("admin.dashboard.metric.latency-hint", {
            max: formatMs(formatters, dashboard.runtime.requestLatencyMaxMs),
          }),
        },
      ],
    },
    {
      title: i18n.t("admin.dashboard.cluster.pipeline"),
      description: i18n.t("admin.dashboard.cluster.pipeline-description"),
      to: `${ROUTES.admin.performance}?tab=queues`,
      items: [
        {
          label: i18n.t("admin.dashboard.metric.queue-backlog"),
          value: formatMetricNumber(
            formatters,
            dashboard.queueSummary.pendingReadyTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.queue-backlog-hint", {
            count: dashboard.queueSummary.queues.length,
          }),
          tone: backlogTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.queue-failed"),
          value: formatMetricNumber(
            formatters,
            dashboard.queueSummary.failedTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.queue-failed-hint"),
          tone: failedJobsTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.metrics-active-series"),
          value: formatMetricNumber(
            formatters,
            dashboard.metricsPipeline.activeSeries,
          ),
          hint: i18n.t("admin.dashboard.metric.metrics-active-series-hint"),
          tone: metricsTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.metrics-last-flush"),
          value: dashboard.metricsPipeline.lastFlushAt
            ? formatDateTime(formatters, dashboard.metricsPipeline.lastFlushAt)
            : "—",
          hint: i18n.t("admin.dashboard.metric.metrics-last-flush-hint", {
            count: dashboard.metricsPipeline.lastFlushCount,
          }),
          tone: metricsTone,
        },
      ],
    },
    {
      title: i18n.t("admin.dashboard.cluster.activity"),
      description: i18n.t("admin.dashboard.cluster.activity-description"),
      to: ROUTES.admin.workspaces,
      items: [
        {
          label: i18n.t("admin.dashboard.sync-active-users"),
          value: formatMetricNumber(formatters, dashboard.syncActiveUsers),
          hint: i18n.t("admin.dashboard.active-window", {
            size: syncWindowHours,
          }),
          tone: "info",
        },
        {
          label: i18n.t("admin.dashboard.metric.telemetry-doc-ops"),
          value: formatMetricNumber(
            formatters,
            dashboard.telemetryPipeline.acceptedTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.telemetry-doc-ops-hint"),
          tone: telemetryTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.telemetry-buffer"),
          value: formatMetricNumber(
            formatters,
            dashboard.telemetryPipeline.hotBufferLen,
          ),
          hint: i18n.t("admin.dashboard.metric.telemetry-buffer-hint"),
          tone: telemetryTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.metrics-accepted"),
          value: formatMetricNumber(
            formatters,
            dashboard.metricsPipeline.acceptedTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.metrics-accepted-hint"),
          tone: metricsTone,
        },
      ],
    },
    {
      title: i18n.t("admin.dashboard.cluster.product"),
      description: i18n.t("admin.dashboard.cluster.product-description"),
      to: ROUTES.admin.ai,
      items: [
        {
          label: i18n.t("admin.dashboard.copilot-conversations"),
          value: formatMetricNumber(formatters, dashboard.copilotConversations),
          hint: i18n.t("admin.dashboard.metric.copilot-hint"),
        },
        {
          label: i18n.t("admin.dashboard.metric.business-samples"),
          value: formatMetricNumber(
            formatters,
            dashboard.metricsPipeline.persisted24H,
          ),
          hint: i18n.t("admin.dashboard.metric.business-samples-hint"),
          tone: metricsTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.product-rollups"),
          value: formatMetricNumber(
            formatters,
            dashboard.metricsPipeline.dailyRollups7D,
          ),
          hint: i18n.t("admin.dashboard.metric.product-rollups-hint"),
        },
        {
          label: i18n.t("admin.dashboard.metric.shared-links-window"),
          value: shouldShowTopSharedLinks
            ? `${dashboard.topSharedLinksWindow.effectiveSize}d`
            : "—",
          hint: i18n.t("admin.dashboard.metric.shared-links-window-hint"),
          tone: "warning",
        },
      ],
    },
    {
      title: i18n.t("admin.dashboard.cluster.security"),
      description: i18n.t("admin.dashboard.cluster.security-description"),
      to: `${ROUTES.admin.security}?tab=captcha`,
      items: [
        {
          label: i18n.t("admin.dashboard.metric.captcha-verified"),
          value: formatMetricNumber(
            formatters,
            dashboard.captcha.verifiedTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.captcha-verified-hint"),
          tone: securityTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.captcha-rejected"),
          value: formatMetricNumber(
            formatters,
            dashboard.captcha.rejectedTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.captcha-rejected-hint"),
          tone: dashboard.captcha.rejectedTotal > 0 ? "warning" : "success",
        },
        {
          label: i18n.t("admin.dashboard.metric.honeypot"),
          value: formatMetricNumber(
            formatters,
            dashboard.captcha.honeypotTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.honeypot-hint"),
          tone: dashboard.captcha.honeypotTotal > 0 ? "error" : "success",
        },
        {
          label: i18n.t("admin.dashboard.metric.hmac"),
          value: dashboard.captcha.hmacKeyConfigured
            ? i18n.t("admin.dashboard.yes")
            : i18n.t("admin.dashboard.no"),
          hint: i18n.t("admin.dashboard.metric.hmac-hint"),
          tone: dashboard.captcha.hmacKeyConfigured ? "success" : "error",
        },
      ],
    },
    {
      title: i18n.t("admin.dashboard.cluster.capacity"),
      description: i18n.t("admin.dashboard.cluster.capacity-description"),
      to: ROUTES.admin.storage,
      items: [
        {
          label: i18n.t("admin.dashboard.managed-storage"),
          value: formatAdminBytes(i18n.language, totalStorageBytes),
          hint: `${i18n.t("admin.dashboard.workspace-storage")} ${formatAdminBytes(i18n.language, dashboard.workspaceStorageBytes)} · ${i18n.t("admin.dashboard.blob-storage")} ${formatAdminBytes(i18n.language, dashboard.blobStorageBytes)}`,
          tone: "success",
        },
        {
          label: i18n.t("admin.dashboard.metric.db-pool"),
          value: dashboard.dbPool
            ? `${dashboard.dbPool.active}/${dashboard.dbPool.max}`
            : "—",
          hint: i18n.t("admin.dashboard.metric.db-pool-hint"),
          tone: dbPoolRatio > 0.85 ? "error" : "info",
        },
        {
          label: i18n.t("admin.dashboard.metric.users"),
          value: formatMetricNumber(formatters, dashboard.dbPool?.userCount),
          hint: i18n.t("admin.dashboard.metric.users-hint"),
        },
        {
          label: i18n.t("admin.dashboard.metric.workspaces"),
          value: formatMetricNumber(
            formatters,
            dashboard.dbPool?.workspaceCount,
          ),
          hint: i18n.t("admin.dashboard.metric.workspaces-hint"),
        },
      ],
    },
    {
      title: i18n.t("admin.dashboard.cluster.telemetry"),
      description: i18n.t("admin.dashboard.cluster.telemetry-description"),
      to: `${ROUTES.admin.system}?tab=observability`,
      items: [
        {
          label: i18n.t("admin.dashboard.metric.telemetry-accepted"),
          value: formatMetricNumber(
            formatters,
            dashboard.telemetryPipeline.acceptedTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.telemetry-accepted-hint"),
          tone: telemetryTone,
        },
        {
          label: i18n.t("admin.dashboard.metric.telemetry-rejected"),
          value: formatMetricNumber(
            formatters,
            dashboard.telemetryPipeline.rejectedTotal,
          ),
          hint: i18n.t("admin.dashboard.metric.telemetry-rejected-hint"),
          tone:
            dashboard.telemetryPipeline.rejectedTotal > 0
              ? "warning"
              : "success",
        },
        {
          label: i18n.t("admin.dashboard.metric.cache-hit-rate"),
          value: formatters.percent.format(cacheHitRate),
          hint: i18n.t("admin.dashboard.metric.cache-hit-rate-hint", {
            count: cacheLookups,
          }),
          tone: cacheHitRate > 0.8 ? "success" : "info",
        },
        {
          label: i18n.t("admin.dashboard.metric.telemetry-dedupe"),
          value: formatters.percent.format(
            dashboard.telemetryPipeline.dedupeHitRate,
          ),
          hint: i18n.t("admin.dashboard.metric.telemetry-dedupe-hint"),
        },
      ],
    },
  ];
  return (
    <AdminPageFrame
      title={i18n.t("admin.dashboard.title")}
      routeAnchor="admin-route-dashboard"
      actions={
        <SettingsToolbar>
          <SettingsStatusText>
            {i18n.t("admin.dashboard.updated-at", {
              time: formatDateTime(formatters, dashboard.generatedAt),
            })}
          </SettingsStatusText>
          <Button
            type="button"
            variant="plain"
            loading={isValidating}
            onClick={() => void refresh()}
            disabled={isValidating}
          >
            {i18n.t("admin.dashboard.refresh")}
          </Button>
        </SettingsToolbar>
      }
    >
      <AdminPageScroll>
        <Stack>
          <OperationalReadinessNotice />
          {dataNotice}

          <SimpleGrid
            cols={{ base: 1, lg: 4 }}
            data-testid="dashboard-hero-kpis"
          >
            {[
              {
                id: "uptime",
                label: i18n.t("admin.dashboard.metric.uptime"),
                value: formatAdminDuration(
                  i18n.language,
                  dashboard.runtime.processUptimeSeconds,
                ),
                hint: i18n.t("admin.dashboard.metric.uptime-hint"),
                tone: uptimeTone,
              },
              {
                id: "error-rate",
                label: i18n.t("admin.dashboard.metric.error-rate"),
                value: formatters.percent.format(
                  dashboard.runtime.requestErrorRate,
                ),
                hint: `${formatMetricNumber(formatters, dashboard.runtime.requestsErrorTotal)} / ${formatMetricNumber(formatters, dashboard.runtime.requestsTotal)}`,
                tone: errorRateTone,
              },
              {
                id: "queue-backlog",
                label: i18n.t("admin.dashboard.metric.queue-backlog"),
                value: formatMetricNumber(
                  formatters,
                  dashboard.queueSummary.pendingReadyTotal,
                ),
                hint: i18n.t("admin.dashboard.metric.queue-backlog-hint", {
                  count: dashboard.queueSummary.queues.length,
                }),
                tone: backlogTone,
              },
              {
                id: "queue-failed",
                label: i18n.t("admin.dashboard.metric.queue-failed"),
                value: formatMetricNumber(
                  formatters,
                  dashboard.queueSummary.failedTotal,
                ),
                hint: i18n.t("admin.dashboard.metric.queue-failed-hint"),
                tone: failedJobsTone,
              },
            ].map((metric) => (
              <MetricCard
                key={metric.id}
                data-testid={`dashboard-hero-kpi-${metric.id}`}
                label={metric.label}
                value={metric.value}
                hint={metric.hint}
                status={
                  <DashboardStatusDot
                    tone={metric.tone}
                    label={i18n.t(DASHBOARD_STATUS_LABEL_KEYS[metric.tone])}
                  />
                }
              />
            ))}
          </SimpleGrid>

          <SimpleGrid cols={{ base: 1, lg: 2 }}>
            <Stack component="section">
              <Group justify="space-between" align="flex-start">
                <SettingsHeadingGroup>
                  <SettingsSectionHeading>
                    {i18n.t("admin.dashboard.sync-active-users-trend")}
                  </SettingsSectionHeading>
                  <SettingsSectionDescription>
                    {i18n.t("admin.dashboard.minute-bucket", {
                      size: syncWindowHours,
                    })}
                  </SettingsSectionDescription>
                </SettingsHeadingGroup>
                <MetricValue>
                  {formatMetricNumber(formatters, dashboard.syncActiveUsers)}
                </MetricValue>
              </Group>
              <Group justify="flex-end" wrap="wrap">
                <MyoxusSegmentedControl
                  layout="inline"
                  testId="sync-history-window"
                  aria-label={i18n.t("admin.dashboard.sync-history")}
                  value={String(syncHistoryHours)}
                  onChange={(next) => setSyncHistoryHours(Number(next))}
                  data={SYNC_HOUR_OPTIONS.map((option) => ({
                    value: String(option),
                    label: i18n.t("admin.dashboard.window-hours-short", {
                      count: option,
                    }),
                    testId: `sync-history-window-${option}`,
                  }))}
                />
              </Group>
              <TrendChart
                ariaLabel={i18n.t("admin.dashboard.sync-active-users-trend")}
                points={syncPoints}
                start={formatDateTime(formatters, dashboard.syncWindow.from)}
                end={formatDateTime(formatters, dashboard.syncWindow.to)}
                primaryLabel={i18n.t("admin.dashboard.sync-active-users")}
                primaryFormatter={(value) => formatters.int.format(value)}
              />
            </Stack>
            <Stack component="section">
              <Group justify="space-between" align="flex-start">
                <SettingsHeadingGroup>
                  <SettingsSectionHeading>
                    {i18n.t("admin.dashboard.storage-trend")}
                  </SettingsSectionHeading>
                  <SettingsSectionDescription>
                    {i18n.t("admin.dashboard.day-bucket", {
                      size: dashboard.storageWindow.effectiveSize,
                    })}
                  </SettingsSectionDescription>
                </SettingsHeadingGroup>
                <MetricValue>
                  {formatAdminBytes(i18n.language, totalStorageBytes)}
                </MetricValue>
              </Group>
              <Group justify="flex-end" wrap="wrap">
                <MyoxusSegmentedControl
                  layout="inline"
                  testId="storage-history-window"
                  aria-label={i18n.t("admin.dashboard.storage-history")}
                  value={String(storageHistoryDays)}
                  onChange={(next) => setStorageHistoryDays(Number(next))}
                  data={STORAGE_DAY_OPTIONS.map((option) => ({
                    value: String(option),
                    label: i18n.t("admin.dashboard.window-days-short", {
                      count: option,
                    }),
                    testId: `storage-history-window-${option}`,
                  }))}
                />
              </Group>
              <TrendChart
                ariaLabel={i18n.t("admin.dashboard.storage-trend")}
                points={storagePoints}
                start={formatDate(formatters, dashboard.storageWindow.from)}
                end={formatDate(formatters, dashboard.storageWindow.to)}
                primaryLabel={i18n.t("admin.dashboard.workspace-storage")}
                primaryFormatter={(value) =>
                  formatAdminBytes(i18n.language, value)
                }
                secondaryLabel={i18n.t("admin.dashboard.blob-storage")}
              />
            </Stack>
            <Stack component="section">
              <Group justify="space-between" align="flex-start">
                <SettingsHeadingGroup>
                  <SettingsSectionHeading>
                    {i18n.t("admin.dashboard.metric.rps")}
                  </SettingsSectionHeading>
                  <SettingsSectionDescription>
                    {i18n.t("admin.dashboard.metric.latency-hint", {
                      max: formatMs(
                        formatters,
                        dashboard.runtime.requestLatencyMaxMs,
                      ),
                    })}
                  </SettingsSectionDescription>
                </SettingsHeadingGroup>
                <MetricValue>
                  {formatters.decimal.format(
                    dashboard.runtime.requestThroughputRps,
                  )}
                </MetricValue>
              </Group>
              <SignalBarChart
                ariaLabel={`${i18n.t("admin.dashboard.metric.rps")} / ${i18n.t("admin.dashboard.metric.latency")}`}
                items={[
                  {
                    label: i18n.t("admin.dashboard.metric.rps"),
                    value: dashboard.runtime.requestThroughputRps,
                    max: runtimeThroughputScale,
                    tone: "info",
                    valueLabel: formatters.decimal.format(
                      dashboard.runtime.requestThroughputRps,
                    ),
                  },
                  {
                    label: i18n.t("admin.dashboard.metric.latency"),
                    value: dashboard.runtime.requestLatencyAvgMs,
                    max: runtimeLatencyScale,
                    tone: avgLatencyTone,
                    valueLabel: formatMs(
                      formatters,
                      dashboard.runtime.requestLatencyAvgMs,
                    ),
                  },
                  {
                    label: i18n.t("admin.dashboard.metric.runtime-max"),
                    value: dashboard.runtime.requestLatencyMaxMs,
                    max: runtimeLatencyScale,
                    tone:
                      dashboard.runtime.requestLatencyMaxMs >= 5000
                        ? "error"
                        : "info",
                    valueLabel: formatMs(
                      formatters,
                      dashboard.runtime.requestLatencyMaxMs,
                    ),
                  },
                ]}
              />
            </Stack>
            <Stack component="section">
              <Group justify="space-between" align="flex-start">
                <SettingsHeadingGroup>
                  <SettingsSectionHeading>
                    {i18n.t("admin.dashboard.metric.db-pool")}
                  </SettingsSectionHeading>
                  <SettingsSectionDescription>
                    {i18n.t("admin.dashboard.metric.db-pool-hint")}
                  </SettingsSectionDescription>
                </SettingsHeadingGroup>
                <MetricValue>
                  {dashboard.dbPool
                    ? `${dashboard.dbPool.active}/${dashboard.dbPool.max}`
                    : "—"}
                </MetricValue>
              </Group>
              {dashboard.dbPool ? (
                <Group align="center" wrap="nowrap">
                  <RingProgress
                    size={96}
                    thickness={10}
                    roundCaps
                    data-testid="db-pool-ring"
                    sections={[
                      {
                        value: dbPoolActivePercent,
                        color: dbPoolActiveColor,
                      },
                      {
                        value: dbPoolIdlePercent,
                        color: "myoxusInfo",
                      },
                    ]}
                    label={
                      <Text ta="center" data-testid="db-pool-ring-label">
                        {formatters.percent.format(dbPoolRatio)}
                      </Text>
                    }
                  />
                  <Box flex={1} miw={0}>
                    <SignalBarChart
                      ariaLabel={i18n.t("admin.dashboard.metric.db-pool")}
                      items={[
                        {
                          label: i18n.t("admin.dashboard.metric.db-active"),
                          value: dashboard.dbPool.active,
                          max: dbPoolMax,
                          tone: capacityTone,
                          valueLabel: formatMetricNumber(
                            formatters,
                            dashboard.dbPool?.active,
                          ),
                        },
                        {
                          label: i18n.t("admin.dashboard.metric.db-idle"),
                          value: dashboard.dbPool.idle,
                          max: dbPoolMax,
                          tone: "info",
                          valueLabel: formatMetricNumber(
                            formatters,
                            dashboard.dbPool?.idle,
                          ),
                        },
                        {
                          label: i18n.t("admin.dashboard.metric.db-max"),
                          value: dashboard.dbPool.max,
                          max: dbPoolMax,
                          tone: "neutral",
                          valueLabel: formatMetricNumber(
                            formatters,
                            dashboard.dbPool?.max,
                          ),
                        },
                      ]}
                    />
                  </Box>
                </Group>
              ) : (
                <SettingsEmptyState title={i18n.t("admin.dashboard.no-data")} />
              )}
            </Stack>
          </SimpleGrid>

          <SimpleGrid cols={{ base: 1, lg: 2 }}>
            {clusters.map((cluster) => (
              <Stack key={cluster.title} component="section">
                <SettingsHeadingGroup>
                  <SettingsSectionHeading>
                    {cluster.title}
                  </SettingsSectionHeading>
                  <SettingsSectionDescription>
                    {cluster.description}
                  </SettingsSectionDescription>
                </SettingsHeadingGroup>
                <TableScrollContainer>
                  <Table>
                    <TableBody>
                      {cluster.items.map((item) => (
                        <TableRow key={item.label}>
                          <TableCell>
                            <Stack>
                              <Text>{item.label}</Text>
                              {item.hint ? (
                                <SettingsStatusText>
                                  {item.hint}
                                </SettingsStatusText>
                              ) : null}
                            </Stack>
                          </TableCell>
                          <TableCell ta="right">
                            <Group justify="flex-end">
                              <MetricValue>{item.value}</MetricValue>
                              {item.tone ? (
                                <DashboardStatusDot
                                  tone={item.tone}
                                  label={i18n.t(
                                    DASHBOARD_STATUS_LABEL_KEYS[item.tone],
                                  )}
                                />
                              ) : null}
                            </Group>
                          </TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                </TableScrollContainer>
                <NavigationLink
                  component={Link}
                  to={cluster.to}
                  label={i18n.t("admin.common.details")}
                  aria-label={`${i18n.t("admin.common.details")}: ${cluster.title}`}
                />
              </Stack>
            ))}
          </SimpleGrid>

          {shouldShowTopSharedLinks ? (
            <Suspense fallback={<DashboardSkeletonCard />}>
              <TopSharedLinksSection
                sharedLinkWindowDays={sharedLinkWindowDays}
                onWindowDaysChange={setSharedLinkWindowDays}
              />
            </Suspense>
          ) : null}
        </Stack>
      </AdminPageScroll>
    </AdminPageFrame>
  );
}

export function DashboardPage() {
  return (
    <Suspense fallback={<DashboardPageSkeleton />}>
      <DashboardPageContent />
    </Suspense>
  );
}

export { DashboardPage as Component };
