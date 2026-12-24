// SPDX-License-Identifier: AGPL-3.0-or-later
// Live two-node Valkey Sentinel primary-failover verification (V1P2-22).
// Owned and cleaned up by build/scripts/test/run-multi-instance.sh.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { io } from "socket.io-client";
import * as Y from "yjs";

const {
  MYOXUS_MI_API1_URL: api1,
  MYOXUS_MI_API2_URL: api2,
  MYOXUS_MI_PROJECT: project,
  MYOXUS_MI_RUN_ID: runId,
  MYOXUS_MI_ADMIN_EMAIL: email,
  MYOXUS_MI_ADMIN_PASSWORD: password,
} = process.env;

assert(
  api1 && api2 && project && runId && email && password,
  "owning Sentinel multi-instance fixture required",
);

const compose = [
  "compose",
  "-p",
  project,
  "-f",
  "build/server/docker-compose.multi-instance-sentinel.yml",
];

function docker(...args) {
  return execFileSync("docker", [...compose, ...args], {
    encoding: "utf8",
    timeout: 30_000,
    maxBuffer: 4 * 1024 * 1024,
  }).trim();
}

function sentinelMasterHost() {
  for (const service of [
    "valkey-sentinel-1",
    "valkey-sentinel-2",
    "valkey-sentinel-3",
  ]) {
    try {
      const out = docker(
        "exec",
        "-T",
        service,
        "valkey-cli",
        "-p",
        "26379",
        "--raw",
        "SENTINEL",
        "get-master-addr-by-name",
        "mymaster",
      );
      const host = out.split("\n")[0]?.trim();
      if (host) return host;
    } catch {
      // Try next sentinel node.
    }
  }
  return "";
}

function containerIp(service) {
  const id = docker("ps", "-q", service);
  assert(id, `container id missing for ${service}`);
  const ip = execFileSync(
    "docker",
    [
      "inspect",
      "--format",
      "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
      id,
    ],
    { encoding: "utf8", timeout: 10_000 },
  ).trim();
  assert(ip, `IPv4 address missing for ${service}`);
  return ip;
}

function containerState(service) {
  const id = docker("ps", "-q", service);
  assert(id, `container id missing for ${service}`);
  const raw = execFileSync(
    "docker",
    [
      "inspect",
      "--format",
      "{{.State.StartedAt}}|{{.RestartCount}}|{{.State.Running}}",
      id,
    ],
    { encoding: "utf8", timeout: 10_000 },
  ).trim();
  const [startedAt, restarts, running] = raw.split("|");
  return { startedAt, restarts: Number(restarts), running: running === "true" };
}

async function until(predicate, label, timeoutMs = 30_000, intervalMs = 250) {
  const deadline = Date.now() + timeoutMs;
  let lastErr = null;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) return;
      lastErr = null;
    } catch (err) {
      lastErr = err;
    }
    await delay(intervalMs);
  }
  throw new Error(
    `deadline exceeded (${timeoutMs}ms): ${label}${lastErr ? ` (last error: ${lastErr.message})` : ""}`,
  );
}

async function fetchReady(baseUrl) {
  const res = await fetch(`${baseUrl}/ready`, {
    signal: AbortSignal.timeout(5_000),
  });
  return res.status;
}

async function login(baseUrl, userEmail) {
  const res = await fetch(`${baseUrl}/api/auth/sign-in`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ email: userEmail, password }),
    signal: AbortSignal.timeout(10_000),
  });
  assert.equal(res.status, 200, `sign-in failed on ${baseUrl} (${res.status})`);
  return res.headers
    .getSetCookie()
    .map((value) => value.split(";")[0])
    .join("; ");
}

async function gql(baseUrl, cookie, query, variables = {}) {
  const res = await fetch(`${baseUrl}/graphql`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Cookie: cookie },
    body: JSON.stringify({ query, variables }),
    signal: AbortSignal.timeout(15_000),
  });
  assert.equal(res.status, 200, `GraphQL HTTP ${res.status} on ${baseUrl}`);
  const payload = await res.json();
  assert(
    !payload.errors,
    `GraphQL errors on ${baseUrl}: ${JSON.stringify(payload.errors)}`,
  );
  return payload.data;
}

const sockets = [];

async function connectPeer(baseUrl, cookie) {
  const socket = io(baseUrl, {
    transports: ["websocket"],
    reconnection: false,
    extraHeaders: { Cookie: cookie },
    autoConnect: false,
  });
  const notifications = [];
  const docBroadcasts = [];
  socket.on("notification:push", (envelope) => {
    notifications.push(envelope);
    socket.emit("notification:ack", { eventId: envelope.eventId });
  });
  socket.on("space:broadcast-doc-updates", (payload) => {
    docBroadcasts.push(payload);
  });
  sockets.push(socket);

  await new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`socket connect timeout: ${baseUrl}`)),
      10_000,
    );
    socket.once("connect", () => {
      clearTimeout(timer);
      resolve();
    });
    socket.once("connect_error", (err) => {
      clearTimeout(timer);
      reject(err);
    });
    socket.connect();
  });

  await new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`notification subscribe timeout: ${baseUrl}`)),
      10_000,
    );
    socket.once("notification:subscribe", (value) => {
      clearTimeout(timer);
      assert.equal(value?.data?.success, true, "notification:subscribe ack");
      resolve();
    });
    socket.emit("notification:subscribe", {});
  });

  return { socket, notifications, docBroadcasts };
}

function emitAck(socket, event, payload) {
  return socket.timeout(10_000).emitWithAck(event, payload);
}

try {
  console.log(
    "==> sentinel failover: verify pre-failover master and readiness",
  );
  const primaryIp = containerIp("valkey-primary");
  const replicaIp = containerIp("valkey-replica");
  assert.notEqual(
    primaryIp,
    replicaIp,
    "primary and replica must have distinct IPs",
  );
  assert.equal(
    sentinelMasterHost(),
    primaryIp,
    "initial Sentinel primary must be valkey-primary",
  );
  assert.equal(await fetchReady(api1), 200, "api-1 pre-failover /ready");
  assert.equal(await fetchReady(api2), 200, "api-2 pre-failover /ready");

  const api1Before = containerState("api-1");
  const api2Before = containerState("api-2");
  assert.equal(api1Before.restarts, 0);
  assert.equal(api2Before.restarts, 0);

  console.log("==> sentinel failover: verify pre-failover sessions & Yjs sync");
  const adminCookie = await login(api1, email);
  const outsiderEmail = `outsider-${runId}@example.test`;
  const outsiderCookie = await login(api1, outsiderEmail);

  const { currentUser: owner } = await gql(
    api2,
    adminCookie,
    "query { currentUser { id email } }",
  );
  assert.equal(owner.email, email, "session created on api-1 valid on api-2");

  const peerA = await connectPeer(api1, adminCookie);
  const peerB = await connectPeer(api2, adminCookie);
  const docId = `sentinel-yjs-${runId}`;
  const userspace = {
    client: "storage",
    clientFormat: "myoxus-native",
    clientCapabilities: "document-metadata,sync",
    spaceType: "userspace",
    spaceId: owner.id,
  };
  for (const peer of [peerA, peerB]) {
    const joined = await emitAck(peer.socket, "space:join", {
      ...userspace,
      clientVersion: "0.41.5",
    });
    assert.equal(joined?.data?.success, true, "pre-failover space:join");
  }
  const preLoad = await emitAck(peerB.socket, "space:load-doc", {
    ...userspace,
    docId,
  });
  assert(!preLoad.error, "pre-failover space:load-doc");

  const preDoc = new Y.Doc();
  preDoc.getMap("sentinel").set("phase", "before-failover");
  const prePush = await emitAck(peerA.socket, "space:push-doc-update", {
    ...userspace,
    docId,
    update: Buffer.from(Y.encodeStateAsUpdate(preDoc)).toString("base64"),
  });
  assert.equal(prePush?.data?.accepted, true, "pre-failover Yjs push");
  await until(
    () => peerB.docBroadcasts.length >= 1,
    "pre-failover cross-node Yjs broadcast",
  );
  preDoc.destroy();
  peerB.docBroadcasts.length = 0;

  console.log(
    "==> sentinel failover: kill valkey-primary and wait for Sentinel promotion",
  );
  docker("kill", "valkey-primary");
  await until(
    () => sentinelMasterHost() === replicaIp,
    `Sentinel promotes valkey-replica (${replicaIp}) to mymaster`,
    25_000,
    500,
  );
  console.log(
    `==> sentinel failover: valkey-replica (${replicaIp}) promoted to primary`,
  );

  // Wait past the 3s /ready probe cache TTL so both nodes execute fresh live
  // probes against the promoted primary across session, queue, and lock roles.
  await delay(3_500);
  await until(
    async () =>
      (await fetchReady(api1)) === 200 && (await fetchReady(api2)) === 200,
    "both API nodes recover /ready == 200 after failover",
    25_000,
    500,
  );
  // Confirm a second uncached probe cycle also stays green.
  await delay(3_500);
  assert.equal(await fetchReady(api1), 200, "api-1 sustained /ready == 200");
  assert.equal(await fetchReady(api2), 200, "api-2 sustained /ready == 200");
  console.log("==> sentinel failover: /ready recovered on api-1 and api-2");

  console.log("==> sentinel failover: verify sessions after failover");
  const freshCookie = await login(api1, email);
  const { currentUser: postUser } = await gql(
    api2,
    freshCookie,
    "query { currentUser { email } }",
  );
  assert.equal(
    postUser.email,
    email,
    "post-failover session valid across nodes",
  );

  console.log(
    "==> sentinel failover: verify cache_bus invalidation after failover",
  );
  const markerOrigin = `http://sentinel-failover-${runId}.localhost`;
  await until(
    async () => {
      const updated = await gql(
        api1,
        freshCookie,
        `mutation Update($updates: [UpdateAppConfigInput!]!) {
          admin { adminUpdateConfig(updates: $updates) { applied } }
        }`,
        {
          updates: [{ module: "server", key: "origin", value: markerOrigin }],
        },
      );
      if (updated?.admin?.adminUpdateConfig?.applied !== true) return false;
      const readBack = await gql(
        api2,
        freshCookie,
        `query { admin { adminConfigValues { modules { groups { fields { path value } } } } } }`,
      );
      return readBack?.admin?.adminConfigValues?.modules?.some((module) =>
        module.groups?.some((group) =>
          group.fields?.some(
            (field) =>
              field.path === "server.origin" && field.value === markerOrigin,
          ),
        ),
      );
    },
    "cache_bus propagates adminUpdateConfig from api-1 to api-2 after failover",
    20_000,
    500,
  );
  console.log("==> sentinel failover: cache_bus invalidation recovered");

  console.log(
    "==> sentinel failover: verify RedisQueue job execution & lease takeover",
  );

  // Pause api-1 BEFORE creating the workspace on api-2 so a frozen container
  // never holds an open PostgreSQL row lock during template reconciliation.
  // Trigger a real invitation notification job through PostgreSQL outbox ->
  // RedisQueue on the promoted primary -> worker execution on api-2.
  docker("pause", "api-1");
  try {
    const wsId = (
      await gql(api2, outsiderCookie, "mutation { createWorkspace { id } }")
    ).createWorkspace.id;
    const invite = (
      await gql(
        api2,
        outsiderCookie,
        `mutation($workspace: String!, $emails: [String!]!) {
          inviteMembers(workspaceId: $workspace, emails: $emails) { inviteId sentSuccess }
        }`,
        { workspace: wsId, emails: [email] },
      )
    ).inviteMembers[0];
    assert.equal(invite.sentSuccess, true, "post-failover inviteMembers");
    const invitePredicate = (env) =>
      env.payload?.payload?.inviteId === invite.inviteId;
    await until(
      () => peerB.notifications.some(invitePredicate),
      "post-failover RedisQueue job executes on api-2 while api-1 is paused",
      25_000,
      250,
    );
  } finally {
    docker("unpause", "api-1");
  }

  // Trigger a second real notification job while api-2 is paused so api-1 also
  // proves independent RedisQueue execution & takeover on the promoted primary.
  docker("pause", "api-2");
  try {
    const wsId2 = (
      await gql(api1, outsiderCookie, "mutation { createWorkspace { id } }")
    ).createWorkspace.id;
    const invite2 = (
      await gql(
        api1,
        outsiderCookie,
        `mutation($workspace: String!, $emails: [String!]!) {
          inviteMembers(workspaceId: $workspace, emails: $emails) { inviteId sentSuccess }
        }`,
        { workspace: wsId2, emails: [email] },
      )
    ).inviteMembers[0];
    assert.equal(
      invite2.sentSuccess,
      true,
      "second post-failover inviteMembers",
    );
    const invite2Predicate = (env) =>
      env.payload?.payload?.inviteId === invite2.inviteId;
    await until(
      () => peerA.notifications.some(invite2Predicate),
      "post-failover RedisQueue job executes on api-1 while api-2 is paused",
      25_000,
      250,
    );
  } finally {
    docker("unpause", "api-2");
  }

  const queueStatus = await gql(
    api2,
    freshCookie,
    `query { admin { queueStatus { queues { name degraded counts { waiting active failed } } } } }`,
  );
  const notifQueue = queueStatus.admin.queueStatus.queues.find(
    (q) => q.name === "notification",
  );
  assert(notifQueue, "notification queue present in queueStatus");
  assert.equal(
    notifQueue.degraded,
    false,
    "notification queue must not be degraded post-failover",
  );
  console.log(
    "==> sentinel failover: RedisQueue & worker lease takeover recovered on both nodes",
  );

  console.log(
    "==> sentinel failover: verify RedisWsAdapter cross-node Yjs fanout",
  );
  const postMarker = `post-failover-yjs-${runId}`;
  let attempt = 0;
  await until(
    async () => {
      attempt += 1;
      const postDoc = new Y.Doc();
      postDoc.getMap("sentinel").set(`after-${attempt}`, postMarker);
      const push = await emitAck(peerA.socket, "space:push-doc-update", {
        ...userspace,
        docId,
        update: Buffer.from(Y.encodeStateAsUpdate(postDoc)).toString("base64"),
      });
      postDoc.destroy();
      assert.equal(push?.data?.accepted, true, "post-failover Yjs push");
      await delay(500);
      for (const broadcast of peerB.docBroadcasts) {
        if (broadcast.docId !== docId) continue;
        const decoded = new Y.Doc();
        for (const update of broadcast.updates ?? []) {
          Y.applyUpdate(decoded, Buffer.from(update, "base64"));
        }
        const values = Array.from(decoded.getMap("sentinel").values());
        decoded.destroy();
        if (values.includes(postMarker)) return true;
      }
      return false;
    },
    "RedisWsAdapter cross-node Yjs fanout from api-1 to api-2 after failover",
    20_000,
    500,
  );
  console.log("==> sentinel failover: cross-node Yjs fanout recovered");

  const api1After = containerState("api-1");
  const api2After = containerState("api-2");
  assert.equal(api1After.running, true, "api-1 still running");
  assert.equal(api2After.running, true, "api-2 still running");
  assert.equal(
    api1After.restarts,
    0,
    "api-1 must not restart during Sentinel failover",
  );
  assert.equal(
    api2After.restarts,
    0,
    "api-2 must not restart during Sentinel failover",
  );
  assert.equal(
    api1After.startedAt,
    api1Before.startedAt,
    "api-1 process start time unchanged",
  );
  assert.equal(
    api2After.startedAt,
    api2Before.startedAt,
    "api-2 process start time unchanged",
  );

  console.log("Valkey Sentinel HA multi-instance failover smoke passed");
} finally {
  sockets.forEach((socket) => {
    try {
      socket.disconnect();
    } catch {
      // ignore disconnect errors during teardown
    }
  });
}
