<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Sizing

[Documentation](../../README.md) / [Operations](../README.md) / [Deployment](./README.md)

Small / Homelab single-host deployments and a two-node Multi-Instance + Valkey
Sentinel HA layout are calibrated against measured 2-hour mixed-workload soak
runs on `dev-02` (see [Measured soak baselines](#measured-soak-baselines)).
Higher user tiers (`Up to 500` and `Up to 5,000`) remain extrapolated starting
estimates that should be validated against your own workload before rollout.
Containers and directly installed servers need the same runtime resources;
builds need separate capacity.

<details>
<summary>On this page</summary>

- [CPU and RAM by user count](#cpu-and-ram-by-user-count)
- [Measured soak baselines](#measured-soak-baselines)
- [Memory limits and database connections](#memory-limits-and-database-connections)
- [Disk and backup storage](#disk-and-backup-storage)
- [Capacity during a host failure](#capacity-during-a-host-failure)
- [Check the estimates against actual use](#check-the-estimates-against-actual-use)

</details>

## CPU and RAM by user count

The table assumes ordinary document editing, Database queries and attachments,
with occasional imports and PDF exports. Assume **10–20% of accounts are actively
working at the same time**. Use your actual busy-hour concurrency if it is known.
Idle browser tabs and Electron clients also keep connections open.

CPU means allocated **vCPUs**, not dedicated physical cores. Use 64-bit CPUs
with sustained capacity and SSD/NVMe for PostgreSQL. The RAM estimates include
the operating system and some spare capacity.

| Tier / Users          | Active at once (assumed) | Suggested initial layout                                                | Total vCPUs | Total RAM                                   | Basis                     |
| --------------------- | ------------------------ | ----------------------------------------------------------------------- | ----------- | ------------------------------------------- | ------------------------- |
| Small / Homelab (1–5) | 1–3                      | API, frontend, PostgreSQL and Valkey on one host (`--profile small`)    | 2           | 4 GiB recommended (2 GiB single-user floor) | **Measured (2h soak)**    |
| Up to 10              | 1–2                      | API, frontend, PostgreSQL and Valkey on one host (`--profile standard`) | 2–4         | 8–16 GiB                                    | Calibrated from soak      |
| Up to 50              | 5–10                     | Single host (`--profile standard`) or 2-node API + Valkey Sentinel HA   | 4–8         | 16 GiB                                      | **Measured (2h HA soak)** |
| Up to 500             | 50–100                   | One larger host, or separate application and data hosts                 | 8–16        | 32–64 GiB                                   | Starting estimate         |
| Up to 5,000           | 500–1,000                | Three application nodes, dedicated PostgreSQL and Valkey Sentinel HA    | 22–44       | 64–128 GiB                                  | Starting estimate         |

For **up to 500 users** with two hosts, a starting allocation is 4–8 vCPU and
16–32 GiB RAM for the application host, plus the same for the data host.
Separating the services makes it easier to expand them independently. It does
not provide automatic failover.

For **up to 5,000 users**, the total above is calculated from:

| Component                            | Count | vCPUs per host | RAM per host |
| ------------------------------------ | ----- | -------------- | ------------ |
| API, embedded workers and PDF export | 3     | 4–8            | 8–16 GiB     |
| PostgreSQL primary                   | 1     | 8–16           | 32–64 GiB    |
| Redis                                | 1     | 2–4            | 8–16 GiB     |

This larger layout requires workload validation and the
[cluster configuration](./multi-instance.md). The total excludes separate
frontend/load-balancer hosts, database/Redis replicas, object-storage servers
and backup servers. Add those resources if they are self-hosted.

Large documents, frequent bulk imports, many simultaneous exports, calendar/Git
sync or embedding backfills can need substantially more capacity. AI inference
and transcription are not included: a locally hosted model needs a separate
CPU/RAM/GPU allocation. External AI still consumes some application capacity
while requests and jobs are running.

![User activity drives CPU and RAM; content growth and recovery needs drive storage](../assets/deployment/sizing.svg)

<details>
<summary>Editable diagram source (Mermaid)</summary>

```mermaid
flowchart LR
  accounts["Total accounts"] --> active["Peak active users<br/>assume 10–20%, then measure"]
  active --> work["Editing + queries + background jobs"]
  work --> cpu["API / workers / DB<br/>CPU and RAM"]
  content["Documents + attachments<br/>growth + retention"] --> disk["DB + blobs + backups<br/>storage and I/O"]
  availability["Required availability"] --> reserve["Replicas + spare capacity<br/>for a host failure"]
  cpu --> validate["Measure under expected load<br/>adjust resources"]
  disk --> validate
  reserve --> validate
```

</details>

## Measured soak baselines

Measured on Linux development host `dev-02` (AMD Ryzen AI 9 HX 370, 22 vCPU,
15 GiB RAM, Debian 13, Docker Compose, PostgreSQL 18, Valkey 9) against the
production distroless `myoxus-api` OCI image (which ships glibc
`MALLOC_ARENA_MAX=2`, `MALLOC_TRIM_THRESHOLD_=131072`, and
`MALLOC_MMAP_THRESHOLD_=131072` matching `myoxus-pdf-compiler` and the shipped
`systemd` unit). Each profile ran a bounded **2-hour (`7,200 s`)** continuous
mixed workload (`load_soak_runner`) against a **10,000-document** indexed
workspace, a **60-row** Database, concurrent Yjs WebSocket editors with
periodic reconnect waves, and periodic Typst PDF/A-2u exports:

| Profile                                   | Workload (2 hours continuous)                                                                          | Operations & health                                        | Idle RAM (combined)                                 | Peak RAM (`docker stats`, combined)                                                    | Final RAM (API)       | Peak CPU (API / PG) | Key p95 / p99 latencies                                                                                        |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------- | --------------------------------------------------- | -------------------------------------------------------------------------------------- | --------------------- | ------------------- | -------------------------------------------------------------------------------------------------------------- |
| **Small / Homelab** (`--profile small`)   | 1 search/list worker, 1 DB worker, 3 Yjs WS peers (`1.5 s` edits, `300 s` reconnect), 1 PDF / `300 s`  | `43,966` ops, `0` errors, `240/240` `/ready` OK, `0` OOMs  | `~232 MiB` (`135.5` API, `84.7` PG, `11.3` Valkey)  | `~708 MiB` (`219.8` API = `10.7%`, `474.3` PG = `46.3%`, `13.5` Valkey = `2.6%`)       | `209.2 MiB` (`10.2%`) | `12.3%` / `21.3%`   | DB `18.3 / 24.5 ms`; Search (10k) `108.6 / 137.6 ms`; WS push `65.2 / 86.2 ms`; PDF `300.3 / 321.7 ms`         |
| **Two-Node Multi-Instance + Sentinel HA** | 2 search/list workers, 2 DB workers, 6 Yjs WS peers across 2 API nodes (`1 s` edits), 2 PDFs / `240 s` | `132,192` ops, `0` errors, `480/480` `/ready` OK, `0` OOMs | `~418 MiB` (`132`/`136` API, `127` PG, `23` Valkey) | `~1.22 GiB` (`276.2`/`268.2` API = `6.7%`, `625.6` PG = `30.5%`, `25.9`/`26.1` Valkey) | `265.5` / `260.5 MiB` | `21.9%` / `52.2%`   | DB `18.7 / 29.5 ms`; Search (10k) `110.6 / 139.7 ms`; WS cross-node `114.2 / 171.2 ms`; PDF `314.5 / 527.1 ms` |

- **Memory stability:** Under the Small / Homelab 2-hour soak, API `[heap]`
  stabilized at `40.8 -> 43.6 MiB` (`+0.5 MiB` across the final 30 minutes) and
  `VmRSS` stabilized at `381.8 -> 383.9 MiB` with zero restarts, panics, or
  monotonic leaks.
- **Database pool & queue headroom:** Peak active PostgreSQL pool connections
  reached `7` (Small) and `8` (Two-Node HA), with max worker queue lag of
  `6.13 s` and `6.38 s` respectively.
- **Cluster & monitoring guidance:** See
  [Multi-instance deployment](./multi-instance.md) for Valkey Sentinel HA and
  pool sizing, and [Observability](../observability/README.md) for production
  readiness probes, latency histograms, and queue-lag alerts.

## Memory limits and database connections

The supplied self-host Compose file supports two documented memory profiles —
the default **Standard** ceilings and the **Small / Homelab** entry profile
calibrated against the 2-hour soak measurements above:

| Service                       | Standard (`mem` / `swap`) | Small / Homelab (`mem` / `swap`) | Measured 2h Small soak peak | Configuration variables                                                                |
| ----------------------------- | ------------------------- | -------------------------------- | --------------------------- | -------------------------------------------------------------------------------------- |
| API, workers and PDF compiler | `6g` / `8g`               | `2g` / `2560m`                   | `219.8 MiB` (`10.7%`)       | `MYOXUS_API_MEMORY_LIMIT`, `MYOXUS_API_MEMORY_SWAP_LIMIT`                              |
| PostgreSQL                    | `4g` / `5g`               | `1g` / `1536m`                   | `474.3 MiB` (`46.3%`)       | `POSTGRES_MEMORY_LIMIT`, `POSTGRES_MEMORY_SWAP_LIMIT`                                  |
| Valkey (Redis-compatible)     | `2g` / `3g`               | `512m` / `768m`                  | `13.5 MiB` (`2.6%`)         | `VALKEY_MEMORY_LIMIT`, `VALKEY_MEMORY_SWAP_LIMIT` (`REDIS_MEMORY_*` aliases supported) |

The **Standard** limits sum to **12 GiB** physical RAM ceilings before Nginx,
Docker and the operating system; start with 16 GiB RAM for unmodified defaults.
The **Small / Homelab** limits sum to **3.5 GiB** physical RAM ceilings
(4 GiB recommended VPS/homelab host; 2 GiB single-user evaluation floor for
light editing without concurrent large imports or heavy PDF export bursts).
Although steady-state 2-hour soak peaks stay near `~708 MiB` combined, the
`2g` / `1g` / `512m` Small ceilings are intentionally retained rather than
tightened so `myoxus-pdf-compiler` spikes (up to `1 GiB` per compilation),
large workspace imports (OKF, Notion, Confluence, Office), and PostgreSQL
migrations or `VACUUM` runs have safe transient burst headroom.
Always set all three memory limits and their matching swap ceilings together;
swap does not replace sufficient physical RAM.

PDF export starts the sibling `myoxus-pdf-compiler` process. Include its peak
memory in the API allocation. PostgreSQL memory varies with query concurrency;
`work_mem` can be used by several operations at once. Redis needs room for
allocator overhead, connections and persistence peaks when persistence is enabled.

Each API node also adds a database pool. Budget the total pool connections,
listener connections, CLI and monitoring against PostgreSQL's connection limit.
See the [cluster connection calculation](./multi-instance.md#postgresql).

## Disk and backup storage

User count alone is a poor predictor of storage. Text documents take much less
space than retained PDFs, images and videos. The following gives a rough initial
budget; measure attachment retention and database growth separately.

| Users       | Initial online disk budget                        | Assumption                                                             |
| ----------- | ------------------------------------------------- | ---------------------------------------------------------------------- |
| Up to 10    | 80–150 GiB SSD                                    | System, application files, database and modest attachments on one disk |
| Up to 50    | 150–300 GiB SSD                                   | The same layout, with more room for attachments and temporary files    |
| Up to 500   | 100–200 GiB database disk; 0.5–1 TiB file storage | Roughly 1 GiB retained attachments per user, plus reserve              |
| Up to 5,000 | 0.5–1 TiB database disk; 5–10 TiB file storage    | The same attachment assumption; database size must be measured         |

Include indexes, document history, embeddings, WAL, logs, Git mirrors and
import/export temporary files. Allow approximately 30% free disk as a planning
reserve, and revisit it as data grows. These figures are not product quotas.
Backup storage and replication copies are additional.

For example, 500 users retaining 1 GiB of attachments each need about 500 GiB
for those files alone. With 30% free space, provision about 715 GiB before
adding database and backup storage. An attachment-heavy team may need many
times this amount.

Choose network and storage throughput against the recovery target too.
Restoring 1 TiB in four hours requires roughly 73 MiB/s sustained throughput,
before database replay and checks. Verify the complete restore; a nominal disk
or network speed does not establish the recovery time. See
[Backup and restore](../data/backup-and-restore.md).

## Capacity during a host failure

If a cluster must tolerate losing an application host, the remaining hosts must
carry the busy-hour load. For example, three equally sized nodes at 50% CPU
would each reach approximately 75% when that load is distributed over two
nodes. Reconnection and retried jobs create additional load. Test that case
rather than assuming a fixed headroom percentage is sufficient.

Add database and Redis replicas separately. Spare API capacity helps only if
the load balancer, database, Redis and file storage remain available.

## Check the estimates against actual use

Measure with representative documents and attachments, the expected number of
active users, and the integrations that will be enabled. Include editing,
Database queries, uploads/downloads, PDF exports and background jobs. In a
cluster, also test a node drain and failure. Use an isolated test installation.

Watch response latency, CPU, API/compiler memory, database connection waits,
query and disk latency, Redis memory, queue backlog and free space through a
busy period. Define acceptable response times and backlog recovery before
comparing the results.

Expand when memory limits or disk reserves are approached, queues keep growing,
or response times exceed the target. First identify whether the limiting
component is the API, database or storage: adding API instances will not fix a
slow database or saturated disk. Use [Observability](../observability/README.md)
for ongoing monitoring.
