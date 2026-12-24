// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { buildQrSvgData, encodeQrMatrix } from "./qr-svg";

describe("client-local TOTP QR SVG generator", () => {
  it("renders finder patterns and quiet zone deterministically for otpauth URIs", () => {
    const uri =
      "otpauth://totp/Myoxus:alice%40example.com?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Myoxus&algorithm=SHA1&digits=6&period=30";
    const matrix = encodeQrMatrix(uri);

    expect(matrix.size).toBeGreaterThanOrEqual(37);
    // Top-left 7x7 finder border must be dark, inner 5x5 ring light, 3x3 center dark
    expect(matrix.modules[0][0]).toBe(true);
    expect(matrix.modules[1][1]).toBe(false);
    expect(matrix.modules[3][3]).toBe(true);
    // Fixed dark module at (size - 8, 8)
    expect(matrix.modules[matrix.size - 8][8]).toBe(true);

    const svg1 = buildQrSvgData(uri);
    const svg2 = buildQrSvgData(uri);
    expect(svg1).toEqual(svg2);
    expect(svg1.viewBoxSize).toBe(matrix.size + 8);
    expect(svg1.pathData.startsWith("M")).toBe(true);
    expect(svg1.pathData).not.toContain("http");
  });

  it("handles long organization issuers up to Version 10-M", () => {
    const longUri =
      "otpauth://totp/Myoxus%20Enterprise%20Workspace:very.long.account.name%40subsidiary.example.org?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Myoxus%20Enterprise%20Workspace&algorithm=SHA1&digits=6&period=30";
    const result = buildQrSvgData(longUri);
    expect(result.viewBoxSize).toBeGreaterThanOrEqual(53);
    expect(result.pathData.length).toBeGreaterThan(200);
  });
});
