// SPDX-License-Identifier: AGPL-3.0-or-later
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  encryptPBKDF2,
  isWebCryptoAvailable,
  WebCryptoUnavailableError,
} from "./encrypt";

describe("integration encryptPBKDF2 secure-context boundary", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  test("derives deterministic PBKDF2 hex when crypto.subtle is available", async () => {
    expect(isWebCryptoAvailable()).toBe(true);
    const derived = await encryptPBKDF2("sample-token", "salt", 1000);
    expect(derived).toMatch(/^[0-9a-f]{64}$/);
  });

  test("fails closed with WebCryptoUnavailableError when crypto.subtle is unavailable", async () => {
    vi.stubGlobal("crypto", { subtle: undefined });
    expect(isWebCryptoAvailable()).toBe(false);
    await expect(encryptPBKDF2("sample-token")).rejects.toBeInstanceOf(
      WebCryptoUnavailableError,
    );
  });
});
