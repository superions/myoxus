# Prometheus alert rules

[Documentation](../../../../README.md) / [Operations](../../../README.md) / [Observability](../../README.md) / [Monitoring](../README.md)

Prometheus alert rule definitions for the Myoxus server.

## Files

| File                           | Contents                                                                                                                                                                                                                                  |
| ------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [`alerts.yaml`](./alerts.yaml) | Production SLO and invariant alerts covering HTTP 5xx error rate, p95 latency, PostgreSQL pool exhaustion, Redis role disconnect, `/ready` unhealthy, worker failures/dead-letter/lag, PDF timeout/size spikes, and Yjs push replay ratio |

## Usage

Add `alerts.yaml` to your Prometheus `rule_files` configuration:

```yaml
rule_files:
  - /etc/prometheus/rules/alerts.yaml
```

The Myoxus API exposes Prometheus text at `GET /metrics/prometheus` (including
low-cardinality `myoxus_http_requests_total`, `myoxus_http_request_duration_seconds`,
`myoxus_ready_status`, `myoxus_readiness_dependency_up`, real
`myoxus_worker_queue_lag_seconds` / `myoxus_worker_queue_dead_letter`, and
business series). `GET /metrics` is the JSON operational snapshot. Tune the
bundled SLO thresholds to match your deployment's error budget.

## Related

- [Grafana dashboards](../grafana/README.md)
- [Runbooks](../../../runbooks/README.md) — incident response for triggered alerts
