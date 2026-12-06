// SPDX-License-Identifier: AGPL-3.0-or-later
import { createHash } from "node:crypto";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createUuidV4, sha256Hex } from "../utils/crypto.js";

describe("virgultum crypto primitives", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("generates RFC 4122 v4 UUIDs without crypto.randomUUID (non-local HTTP)", () => {
    const getRandomValues = globalThis.crypto.getRandomValues.bind(
      globalThis.crypto,
    );
    vi.stubGlobal("crypto", { getRandomValues, randomUUID: undefined });

    const a = createUuidV4();
    const b = createUuidV4();
    const uuidV4 =
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
    expect(a).toMatch(uuidV4);
    expect(b).toMatch(uuidV4);
    expect(a).not.toBe(b);
  });

  it("computes identical SHA-256 hex digests with and without crypto.subtle", async () => {
    const payload = new TextEncoder().encode("myoxus-non-local-http-template");
    const expected = createHash("sha256").update(payload).digest("hex");

    expect(await sha256Hex(payload)).toBe(expected);

    const getRandomValues = globalThis.crypto.getRandomValues.bind(
      globalThis.crypto,
    );
    vi.stubGlobal("crypto", { getRandomValues, subtle: undefined });
    expect(await sha256Hex(payload)).toBe(expected);
  });
});
