// SPDX-License-Identifier: AGPL-3.0-or-later
//! Integration tests for canonical monitoring assets under
//! `docs/ops/observability/monitoring/` (Prometheus SLO alert rules and Grafana dashboards).

use std::fs;

#[test]
fn monitoring_assets_cover_storage_notifications_search_and_worker() {
  let obs_dashboard_path = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../docs/ops/observability/monitoring/grafana/observability-dashboard.json"
  );
  let biz_dashboard_path = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../docs/ops/observability/monitoring/grafana/business-metrics-dashboard.json"
  );
  let alerts_path = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../docs/ops/observability/monitoring/prometheus/alerts.yaml"
  );

  let dashboard_raw = fs::read_to_string(obs_dashboard_path).expect("canonical observability dashboard json exists");
  let dashboard: serde_json::Value = serde_json::from_str(&dashboard_raw).expect("valid observability dashboard json");
  let panels = dashboard["panels"].as_array().expect("panels array");
  for expected_title in [
    "HTTP p95 Latency by Route Group (s)",
    "Storage Route Errors",
    "Readiness & Mandatory Dependencies",
    "Notifications Queue Pressure",
    "Search Queue Pressure",
    "Worker Queue Lag (s)",
  ] {
    assert!(
      panels.iter().any(|p| p["title"] == expected_title),
      "missing expected observability panel: {expected_title}"
    );
  }

  let biz_raw = fs::read_to_string(biz_dashboard_path).expect("canonical business dashboard json exists");
  let biz_dashboard: serde_json::Value = serde_json::from_str(&biz_raw).expect("valid business dashboard json");
  let biz_panels = biz_dashboard["panels"].as_array().expect("business panels array");
  assert!(
    biz_panels
      .iter()
      .any(|p| p["title"] == "PDF Export Failures (Timeout / TooLarge)"),
    "business dashboard must chart PDF failure classes"
  );
  assert!(
    biz_panels
      .iter()
      .any(|p| p["title"] == "Collab — Yjs Push Replay / No-Op Ratio"),
    "business dashboard must chart Yjs push replay ratio"
  );

  let alerts_raw = fs::read_to_string(alerts_path).expect("canonical alerts yaml exists");
  let alerts: yaml_serde::Value = yaml_serde::from_str(&alerts_raw).expect("valid alerts yaml");
  let groups = alerts["groups"].as_sequence().expect("alert groups sequence");
  let all_rules: Vec<&yaml_serde::Value> = groups
    .iter()
    .flat_map(|g| g["rules"].as_sequence().expect("group rules sequence").iter())
    .collect();

  for expected_alert in [
    "MyoxusHighErrorRate",
    "MyoxusStorageRouteErrors",
    "MyoxusHttpP95LatencyBreach",
    "MyoxusPostgresPoolExhaustion",
    "MyoxusRedisRoleDisconnect",
    "MyoxusReadinessUnhealthy",
    "MyoxusWorkerQueueFailures",
    "MyoxusWorkerQueueLagIndexer",
    "MyoxusWorkerQueueLagCalendarReminder",
    "MyoxusDeadLetterGrowth",
    "MyoxusPdfCompilerTimeoutOrOomSpike",
    "MyoxusYjsPushReplayLoopRatio",
    "MetricsCardinalityDrops",
    "MetricsFlushStalled",
  ] {
    assert!(
      all_rules.iter().any(|r| r["alert"] == expected_alert),
      "missing canonical SLO alert: {expected_alert}"
    );
  }

  // Retired stale duplicate directory must remain absent.
  let retired_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ops/monitoring");
  assert!(
    !std::path::Path::new(retired_dir).exists(),
    "stale duplicate server/ops/monitoring must remain retired"
  );
}
