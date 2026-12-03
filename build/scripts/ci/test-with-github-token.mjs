// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import assert from "node:assert/strict";
import { createVerify, generateKeyPairSync } from "node:crypto";
import test from "node:test";
import {
  buildChildEnv,
  createAppJwt,
  normalizePrivateKey,
  parsePermissions,
  resolveGithubToken,
} from "./with-github-token.mjs";

const { privateKey, publicKey } = generateKeyPairSync("rsa", {
  modulusLength: 2048,
  privateKeyEncoding: { type: "pkcs8", format: "pem" },
  publicKeyEncoding: { type: "spki", format: "pem" },
});

test("GitHub App JWT signs RS256 claims verifiable with the matching public key", () => {
  const now = 1_800_000_000;
  const jwt = createAppJwt("123456", privateKey, now);
  const parts = jwt.split(".");
  assert.equal(parts.length, 3);
  const header = JSON.parse(
    Buffer.from(parts[0], "base64url").toString("utf8"),
  );
  const payload = JSON.parse(
    Buffer.from(parts[1], "base64url").toString("utf8"),
  );
  assert.deepEqual(header, { alg: "RS256", typ: "JWT" });
  assert.deepEqual(payload, { iat: now - 60, exp: now + 540, iss: "123456" });

  const verifier = createVerify("RSA-SHA256");
  verifier.update(`${parts[0]}.${parts[1]}`);
  verifier.end();
  assert.equal(
    verifier.verify(publicKey, Buffer.from(parts[2], "base64url")),
    true,
  );
});

test("normalizePrivateKey accepts raw PEM, escaped-newline PEM and base64 PEM", () => {
  assert.equal(normalizePrivateKey(privateKey), privateKey);
  assert.equal(
    normalizePrivateKey(privateKey.trim().replaceAll("\n", "\\n")),
    privateKey,
  );
  assert.equal(
    normalizePrivateKey(Buffer.from(privateKey, "utf8").toString("base64")),
    privateKey,
  );
  assert.throws(() => normalizePrivateKey("not-a-private-key"), /PEM/);
});

test("resolveGithubToken mints scoped installation tokens and revokes them on cleanup", async () => {
  const calls = [];
  const mintedToken = "ghs_fixtureInstallationToken123456";
  const fetchImpl = async (url, options = {}) => {
    calls.push({
      url,
      method: options.method,
      headers: options.headers,
      body: options.body,
    });
    if (
      url === "https://api.github.com/app/installations/987654/access_tokens" &&
      options.method === "POST"
    ) {
      const auth = options.headers.Authorization;
      assert.match(
        auth,
        /^Bearer [A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/,
      );
      assert.deepEqual(JSON.parse(options.body), {
        repositories: ["myoxus"],
        permissions: { contents: "write", actions: "write" },
      });
      return new Response(JSON.stringify({ token: mintedToken }), {
        status: 201,
      });
    }
    if (
      url === "https://api.github.com/installation/token" &&
      options.method === "DELETE"
    ) {
      assert.equal(options.headers.Authorization, `Bearer ${mintedToken}`);
      return new Response(null, { status: 204 });
    }
    throw new Error(`Unexpected request: ${options.method} ${url}`);
  };

  const resolved = await resolveGithubToken({
    env: {
      MYOXUS_GITHUB_APP_ID: "123456",
      MYOXUS_GITHUB_APP_INSTALLATION_ID: "987654",
      MYOXUS_GITHUB_APP_PRIVATE_KEY: Buffer.from(privateKey).toString("base64"),
      MYOXUS_GITHUB_TOKEN: "github_pat_unused_fallback_token",
    },
    repository: "myoxus",
    permissions: parsePermissions("contents:write,actions:write"),
    fetchImpl,
  });

  assert.equal(resolved.source, "github-app");
  assert.equal(resolved.token, mintedToken);
  await resolved.revoke();
  assert.equal(calls.length, 2);

  const childEnv = buildChildEnv(
    {
      PATH: "/usr/bin",
      MYOXUS_GITHUB_APP_ID: "123456",
      MYOXUS_GITHUB_APP_INSTALLATION_ID: "987654",
      MYOXUS_GITHUB_APP_PRIVATE_KEY: privateKey,
      MYOXUS_GITHUB_TOKEN: "github_pat_unused_fallback_token",
    },
    "GITHUB_RELEASE_TOKEN",
    resolved.token,
  );
  assert.equal(childEnv.GITHUB_RELEASE_TOKEN, mintedToken);
  assert.equal(childEnv.MYOXUS_GITHUB_APP_ID, undefined);
  assert.equal(childEnv.MYOXUS_GITHUB_APP_INSTALLATION_ID, undefined);
  assert.equal(childEnv.MYOXUS_GITHUB_APP_PRIVATE_KEY, undefined);
  assert.equal(childEnv.MYOXUS_GITHUB_TOKEN, undefined);
});

test("resolveGithubToken falls back to MYOXUS_GITHUB_TOKEN only when no App secret is set and fails closed on partial App config", async () => {
  const fallback = await resolveGithubToken({
    env: {
      MYOXUS_GITHUB_APP_ID: "",
      MYOXUS_GITHUB_APP_INSTALLATION_ID: "",
      MYOXUS_GITHUB_APP_PRIVATE_KEY: "",
      MYOXUS_GITHUB_TOKEN: "github_pat_valid_fallback_token",
    },
  });
  assert.equal(fallback.source, "fallback-token");
  assert.equal(fallback.token, "github_pat_valid_fallback_token");
  await fallback.revoke();

  await assert.rejects(
    resolveGithubToken({
      env: {
        MYOXUS_GITHUB_APP_ID: "123456",
        MYOXUS_GITHUB_TOKEN: "github_pat_valid_fallback_token",
      },
    }),
    /Incomplete GitHub App configuration/,
  );

  await assert.rejects(
    resolveGithubToken({ env: {} }),
    /GitHub credentials are required/,
  );
});
