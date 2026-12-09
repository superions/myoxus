/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const useQueryMock = vi.fn();
const mutateQueryResourceMock = vi.fn();

vi.mock("@myoxus/admin/use-query", () => ({
  useQuery: (...args: unknown[]) => useQueryMock(...args),
}));

vi.mock("../../use-mutation", () => ({
  useMutateQueryResource:
    () =>
    (...args: unknown[]) => {
      return mutateQueryResourceMock(...args);
    },
}));

vi.mock("../operational-readiness-notice", () => ({
  OperationalReadinessNotice: () => null,
}));

vi.mock("@myoxus/ui-facade/charts", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@myoxus/ui-facade/charts")>();
  return {
    ...actual,
    AreaChart: ({
      data,
      series,
      connectNulls,
    }: {
      data: unknown;
      series: unknown;
      connectNulls?: boolean;
    }) => (
      <div
        data-testid="mantine-area-chart"
        data-points={JSON.stringify(data)}
        data-series={JSON.stringify(series)}
        data-connect-nulls={String(connectNulls)}
      />
    ),
  };
});

import { DashboardPage } from "./index";

function renderDashboard() {
  return render(
    <MyoxusUIProvider>
      <MemoryRouter>
        <DashboardPage />
      </MemoryRouter>
    </MyoxusUIProvider>,
  );
}

const dashboardData = {
  admin: {
    adminDashboard: {
      syncActiveUsers: 3,
      syncActiveUsersTimeline: [
        { minute: "2026-02-16T10:30:00.000Z", activeUsers: 1 },
        { minute: "2026-02-16T10:31:00.000Z", activeUsers: 3 },
      ],
      syncWindow: {
        from: "2026-02-14T20:30:00.000Z",
        to: "2026-02-16T19:30:00.000Z",
        timezone: "UTC",
        bucket: "minute",
        requestedSize: 2880,
        effectiveSize: 2880,
      },
      copilotConversations: 7,
      workspaceStorageBytes: 375,
      blobStorageBytes: 1024,
      workspaceStorageHistory: [{ date: "2026-02-16", value: 375 }],
      blobStorageHistory: [{ date: "2026-02-16", value: 1024 }],
      storageWindow: {
        from: "2026-01-18T00:00:00.000Z",
        to: "2026-02-16T00:00:00.000Z",
        timezone: "UTC",
        bucket: "day",
        requestedSize: 30,
        effectiveSize: 30,
      },
      topSharedLinksWindow: {
        from: "2026-01-18T00:00:00.000Z",
        to: "2026-02-16T00:00:00.000Z",
        timezone: "UTC",
        bucket: "day",
        requestedSize: 30,
        effectiveSize: 30,
      },
      topSharedLinks: [],
      runtime: {
        processUptimeSeconds: 3661,
        requestsTotal: 1200,
        requestsErrorTotal: 3,
        requestErrorRate: 0.0025,
        requestThroughputRps: 0.4,
        requestLatencyAvgMs: 18.5,
        requestLatencyMaxMs: 250,
      },
      queueSummary: {
        pendingReadyTotal: 4,
        failedTotal: 0,
        queues: [
          {
            queue: "doc",
            pendingReady: 4,
            failed: 0,
            deadLetter: 0,
            queueLagSeconds: 0,
          },
        ],
      },
      metricsPipeline: {
        enabled: true,
        prometheusEnabled: true,
        persistenceEnabled: true,
        activeSeries: 9,
        persisted24H: 44,
        dailyRollups7D: 12,
        lastFlushAt: "2026-02-16T19:29:55.000Z",
        lastFlushCount: 8,
        flushIntervalSeconds: 60,
        offeredTotal: 100,
        acceptedTotal: 99,
        rejectedDisabledTotal: 0,
        cardinalityDropsTotal: 0,
      },
      telemetryPipeline: {
        enabled: true,
        hotBufferLen: 0,
        persisted24H: 20,
        dailyRollups7D: 2,
        lastFlushAt: "2026-02-16T19:29:55.000Z",
        lastFlushCount: 5,
        offeredTotal: 40,
        acceptedTotal: 38,
        rejectedTotal: 2,
        bufferOverflowTotal: 0,
        dedupeHitRate: 0.05,
      },
      captcha: {
        enabled: true,
        hmacKeyConfigured: true,
        verifiedTotal: 11,
        rejectedTotal: 1,
        honeypotTotal: 0,
      },
      dbPool: {
        active: 2,
        idle: 8,
        max: 10,
        userCount: 15,
        workspaceCount: 6,
      },
      cacheMetrics: [
        {
          name: "app_config",
          hitsTotal: 80,
          missesTotal: 20,
          hitRate: 0.8,
          invalidationsLocalTotal: 1,
          invalidationsRemoteTotal: 0,
          entryCount: 3,
        },
      ],
      generatedAt: "2026-02-16T19:30:00.000Z",
    },
  },
};

describe("DashboardPage", () => {
  beforeEach(() => {
    (globalThis as any).environment = {
      isSelfHosted: true,
    };
    useQueryMock.mockReset();
    useQueryMock.mockReturnValue({
      data: dashboardData,
      isValidating: false,
    });
    mutateQueryResourceMock.mockReset();
    mutateQueryResourceMock.mockResolvedValue(undefined);
  });

  afterEach(() => {
    cleanup();
  });

  test("manual refresh revalidates the same typed dashboard resource and variable scope", () => {
    renderDashboard();

    fireEvent.click(screen.getByText("Refresh"));

    expect(mutateQueryResourceMock).toHaveBeenCalledWith(
      expect.objectContaining({
        query: expect.stringContaining("requestThroughputRps"),
      }),
      expect.any(Function),
    );
    const varsFilter = mutateQueryResourceMock.mock.calls[0][1] as (
      vars: unknown,
    ) => boolean;
    expect(varsFilter(useQueryMock.mock.calls[0][0].variables)).toBe(true);
  });

  test("deep-links dashboard clusters to their owning admin tabs", () => {
    renderDashboard();

    const linkFor = (label: string) =>
      screen
        .getByRole("link", { name: `Details: ${label}` })
        .getAttribute("href");

    expect(linkFor("Security & Abuse")).toBe(
      "/adminfrontend/security?tab=captcha",
    );
    expect(linkFor("Metrics & Telemetry")).toBe(
      "/adminfrontend/system?tab=observability",
    );
  });

  test("renders dashboard graphs with Facade AreaChart and sane meter scales", () => {
    renderDashboard();

    const charts = screen.getAllByTestId("mantine-area-chart");
    expect(charts).toHaveLength(2);
    expect(charts[0].getAttribute("data-connect-nulls")).toBe("false");
    expect(JSON.parse(charts[0].getAttribute("data-series")!)).toHaveLength(1);
    expect(JSON.parse(charts[1].getAttribute("data-series")!)).toHaveLength(2);

    expect(
      screen
        .getByRole("progressbar", { name: "Requests/s: 0.4" })
        .getAttribute("aria-valuemax"),
    ).toBe("1");
    expect(
      screen
        .getByRole("progressbar", { name: "Avg latency: 18.5 ms" })
        .getAttribute("aria-valuemax"),
    ).toBe("1000");
    expect(
      screen
        .getByRole("progressbar", { name: "Max latency: 250 ms" })
        .getAttribute("aria-valuemax"),
    ).toBe("1000");
    expect(
      screen
        .getByRole("progressbar", { name: "Active: 2" })
        .getAttribute("aria-valuemax"),
    ).toBe("10");
  });

  test("storage series align by date and retain missing samples instead of invented zero values", () => {
    useQueryMock.mockReturnValue({
      data: {
        admin: {
          adminDashboard: {
            ...dashboardData.admin.adminDashboard,
            workspaceStorageHistory: [{ date: "2026-02-14", value: 0 }],
            blobStorageHistory: [{ date: "2026-02-15", value: 1024 }],
          },
        },
      },
      isValidating: false,
    });
    renderDashboard();
    const points = JSON.parse(
      screen
        .getAllByTestId("mantine-area-chart")[1]
        .getAttribute("data-points")!,
    );
    expect(points).toEqual([
      { label: "2/14/2026", primary: 0, x: 0 },
      { label: "2/15/2026", secondary: 1024, x: 1 },
    ]);
  });

  test("renders hero KPIs as MetricCards, DB pool RingProgress, and updates query variables via inline window controls", () => {
    renderDashboard();

    const heroStrip = screen.getByTestId("dashboard-hero-kpis");
    expect(
      heroStrip.querySelectorAll('[data-myoxus-ui-role="metric-card"]'),
    ).toHaveLength(4);
    expect(screen.getByTestId("db-pool-ring")).toBeTruthy();
    expect(screen.getByTestId("db-pool-ring-label").textContent).toBe("20%");

    fireEvent.click(screen.getByTestId("sync-history-window-6"));
    fireEvent.click(screen.getByTestId("storage-history-window-90"));

    const latestCall = useQueryMock.mock.calls.at(-1)?.[0];
    expect(latestCall?.variables?.input).toMatchObject({
      syncHistoryHours: 6,
      storageHistoryDays: 90,
    });
  });

  test("omits DB pool RingProgress when dbPool data is absent", () => {
    useQueryMock.mockReturnValue({
      data: {
        admin: {
          adminDashboard: {
            ...dashboardData.admin.adminDashboard,
            dbPool: null,
          },
        },
      },
      isValidating: false,
    });
    renderDashboard();

    expect(screen.queryByTestId("db-pool-ring")).toBeNull();
  });
});
