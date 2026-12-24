// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Pure client-local ISO/IEC 18004 QR Code (Byte mode, Error Correction Level M,
 * Versions 1-10) SVG renderer for TOTP `otpauth://` provisioning URIs.
 *
 * Guarantees zero third-party network calls and deterministic SVG output.
 */

interface VersionSpec {
  version: number;
  size: number;
  totalDataCodewords: number;
  ecPerBlock: number;
  g1Blocks: number;
  g1Data: number;
  g2Blocks: number;
  g2Data: number;
  alignment: readonly number[];
}

// ISO/IEC 18004 Table 9 (Error Correction Level M) + Table E.1 alignment centers.
const VERSIONS_M: readonly VersionSpec[] = [
  {
    version: 1,
    size: 21,
    totalDataCodewords: 16,
    ecPerBlock: 10,
    g1Blocks: 1,
    g1Data: 16,
    g2Blocks: 0,
    g2Data: 0,
    alignment: [],
  },
  {
    version: 2,
    size: 25,
    totalDataCodewords: 28,
    ecPerBlock: 16,
    g1Blocks: 1,
    g1Data: 28,
    g2Blocks: 0,
    g2Data: 0,
    alignment: [6, 18],
  },
  {
    version: 3,
    size: 29,
    totalDataCodewords: 44,
    ecPerBlock: 26,
    g1Blocks: 1,
    g1Data: 44,
    g2Blocks: 0,
    g2Data: 0,
    alignment: [6, 22],
  },
  {
    version: 4,
    size: 33,
    totalDataCodewords: 64,
    ecPerBlock: 18,
    g1Blocks: 2,
    g1Data: 32,
    g2Blocks: 0,
    g2Data: 0,
    alignment: [6, 26],
  },
  {
    version: 5,
    size: 37,
    totalDataCodewords: 86,
    ecPerBlock: 24,
    g1Blocks: 2,
    g1Data: 43,
    g2Blocks: 0,
    g2Data: 0,
    alignment: [6, 30],
  },
  {
    version: 6,
    size: 41,
    totalDataCodewords: 108,
    ecPerBlock: 16,
    g1Blocks: 4,
    g1Data: 27,
    g2Blocks: 0,
    g2Data: 0,
    alignment: [6, 34],
  },
  {
    version: 7,
    size: 45,
    totalDataCodewords: 124,
    ecPerBlock: 18,
    g1Blocks: 4,
    g1Data: 31,
    g2Blocks: 0,
    g2Data: 0,
    alignment: [6, 22, 38],
  },
  {
    version: 8,
    size: 49,
    totalDataCodewords: 154,
    ecPerBlock: 22,
    g1Blocks: 2,
    g1Data: 38,
    g2Blocks: 2,
    g2Data: 39,
    alignment: [6, 24, 42],
  },
  {
    version: 9,
    size: 53,
    totalDataCodewords: 182,
    ecPerBlock: 22,
    g1Blocks: 3,
    g1Data: 36,
    g2Blocks: 2,
    g2Data: 37,
    alignment: [6, 26, 46],
  },
  {
    version: 10,
    size: 57,
    totalDataCodewords: 216,
    ecPerBlock: 26,
    g1Blocks: 4,
    g1Data: 43,
    g2Blocks: 1,
    g2Data: 44,
    alignment: [6, 28, 50],
  },
];

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
(() => {
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) {
    GF_EXP[i] = GF_EXP[i - 255];
  }
})();

function gfMul(a: number, b: number): number {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsGenerator(degree: number): Uint8Array {
  let poly = new Uint8Array([1]);
  for (let i = 0; i < degree; i++) {
    const next = new Uint8Array(poly.length + 1);
    const factor = GF_EXP[i];
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], factor);
    }
    poly = next;
  }
  return poly;
}

function rsRemainder(data: Uint8Array, ecCount: number): Uint8Array {
  const gen = rsGenerator(ecCount);
  const rem = new Uint8Array(ecCount);
  for (const byte of data) {
    const factor = byte ^ rem[0];
    rem.copyWithin(0, 1);
    rem[ecCount - 1] = 0;
    if (factor !== 0) {
      for (let j = 0; j < ecCount; j++) {
        rem[j] ^= gfMul(gen[j + 1], factor);
      }
    }
  }
  return rem;
}

function formatBitsM(mask: number): number {
  // EC Level M indicator is 0b00.
  const data = (0b00 << 3) | (mask & 0x7);
  let rem = data << 10;
  for (let i = 4; i >= 0; i--) {
    if (rem & (1 << (i + 10))) {
      rem ^= 0x537 << i;
    }
  }
  return ((data << 10) | rem) ^ 0x5412;
}

function versionBits(version: number): number {
  let rem = version << 12;
  for (let i = 5; i >= 0; i--) {
    if (rem & (1 << (i + 12))) {
      rem ^= 0x1f25 << i;
    }
  }
  return (version << 12) | rem;
}

function maskBit(mask: number, r: number, c: number): boolean {
  switch (mask) {
    case 0:
      return (r + c) % 2 === 0;
    case 1:
      return r % 2 === 0;
    case 2:
      return c % 3 === 0;
    case 3:
      return (r + c) % 3 === 0;
    case 4:
      return (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0;
    case 5:
      return ((r * c) % 2) + ((r * c) % 3) === 0;
    case 6:
      return (((r * c) % 2) + ((r * c) % 3)) % 2 === 0;
    case 7:
      return (((r + c) % 2) + ((r * c) % 3)) % 2 === 0;
    default:
      return false;
  }
}

export interface QrMatrix {
  size: number;
  modules: boolean[][];
}

/** Encode UTF-8 text into a deterministic QR code boolean matrix (EC level M). */
export function encodeQrMatrix(text: string): QrMatrix {
  const bytes = new TextEncoder().encode(text);
  const spec = VERSIONS_M.find((v) => {
    const countBits = v.version >= 10 ? 16 : 8;
    const totalBits = 4 + countBits + bytes.length * 8;
    return totalBits <= v.totalDataCodewords * 8;
  });
  if (!spec) {
    throw new Error("QR payload exceeds Version 10-M capacity (213 bytes)");
  }

  // 1. Encode Byte-mode bitstream + terminator + padding
  const bits: number[] = [];
  const pushBits = (val: number, len: number) => {
    for (let i = len - 1; i >= 0; i--) {
      bits.push((val >>> i) & 1);
    }
  };
  pushBits(0b0100, 4); // Byte mode
  pushBits(bytes.length, spec.version >= 10 ? 16 : 8);
  for (const b of bytes) pushBits(b, 8);
  const capacityBits = spec.totalDataCodewords * 8;
  const termLen = Math.min(4, capacityBits - bits.length);
  pushBits(0, termLen);
  while (bits.length % 8 !== 0) bits.push(0);

  const dataCodewords = new Uint8Array(spec.totalDataCodewords);
  let byteIdx = 0;
  for (let i = 0; i < bits.length; i += 8) {
    let val = 0;
    for (let j = 0; j < 8; j++) val = (val << 1) | bits[i + j];
    dataCodewords[byteIdx++] = val;
  }
  const padBytes = [0xec, 0x11];
  let padToggle = 0;
  while (byteIdx < spec.totalDataCodewords) {
    dataCodewords[byteIdx++] = padBytes[padToggle];
    padToggle ^= 1;
  }

  // 2. Split into RS blocks and interleave data + EC codewords
  const dataBlocks: Uint8Array[] = [];
  const ecBlocks: Uint8Array[] = [];
  let offset = 0;
  for (let b = 0; b < spec.g1Blocks; b++) {
    const slice = dataCodewords.subarray(offset, offset + spec.g1Data);
    offset += spec.g1Data;
    dataBlocks.push(slice);
    ecBlocks.push(rsRemainder(slice, spec.ecPerBlock));
  }
  for (let b = 0; b < spec.g2Blocks; b++) {
    const slice = dataCodewords.subarray(offset, offset + spec.g2Data);
    offset += spec.g2Data;
    dataBlocks.push(slice);
    ecBlocks.push(rsRemainder(slice, spec.ecPerBlock));
  }

  const maxDataLen = Math.max(spec.g1Data, spec.g2Data);
  const finalBytes: number[] = [];
  for (let i = 0; i < maxDataLen; i++) {
    for (const block of dataBlocks) {
      if (i < block.length) finalBytes.push(block[i]);
    }
  }
  for (let i = 0; i < spec.ecPerBlock; i++) {
    for (const block of ecBlocks) {
      finalBytes.push(block[i]);
    }
  }

  // 3. Build base matrix with function patterns
  const size = spec.size;
  const base: boolean[][] = Array.from({ length: size }, () =>
    Array.from({ length: size }, () => false),
  );
  const isFunc: boolean[][] = Array.from({ length: size }, () =>
    Array.from({ length: size }, () => false),
  );

  const setFunc = (r: number, c: number, dark: boolean) => {
    if (r < 0 || r >= size || c < 0 || c >= size) return;
    base[r][c] = dark;
    isFunc[r][c] = true;
  };

  const drawFinder = (top: number, left: number) => {
    for (let dr = -1; dr <= 7; dr++) {
      for (let dc = -1; dc <= 7; dc++) {
        const r = top + dr;
        const c = left + dc;
        if (r < 0 || r >= size || c < 0 || c >= size) continue;
        const inOuter = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6;
        const dark =
          inOuter &&
          (dr === 0 ||
            dr === 6 ||
            dc === 0 ||
            dc === 6 ||
            (dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4));
        setFunc(r, c, dark);
      }
    }
  };

  drawFinder(0, 0);
  drawFinder(0, size - 7);
  drawFinder(size - 7, 0);

  // Timing patterns
  for (let i = 8; i < size - 8; i++) {
    setFunc(6, i, i % 2 === 0);
    setFunc(i, 6, i % 2 === 0);
  }

  // Alignment patterns
  for (const r of spec.alignment) {
    for (const c of spec.alignment) {
      if (isFunc[r][c]) continue;
      for (let dr = -2; dr <= 2; dr++) {
        for (let dc = -2; dc <= 2; dc++) {
          const dist = Math.max(Math.abs(dr), Math.abs(dc));
          setFunc(r + dr, c + dc, dist !== 1);
        }
      }
    }
  }

  // Reserve format info areas + fixed dark module
  for (let i = 0; i <= 8; i++) {
    if (!isFunc[8][i]) setFunc(8, i, false);
    if (!isFunc[i][8]) setFunc(i, 8, false);
  }
  for (let i = size - 8; i < size; i++) {
    if (!isFunc[8][i]) setFunc(8, i, false);
    if (!isFunc[i][8]) setFunc(i, 8, false);
  }
  setFunc(size - 8, 8, true);

  // Version info blocks (versions >= 7)
  if (spec.version >= 7) {
    const vBits = versionBits(spec.version);
    for (let i = 0; i < 18; i++) {
      const dark = ((vBits >>> i) & 1) === 1;
      const a = Math.floor(i / 3);
      const b = size - 11 + (i % 3);
      setFunc(a, b, dark);
      setFunc(b, a, dark);
    }
  }

  // Place data bits in 2-column zigzag order
  let bitIndex = 0;
  const totalBits = finalBytes.length * 8;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    const upward = ((right + 1) & 2) === 0;
    for (let step = 0; step < size; step++) {
      const r = upward ? size - 1 - step : step;
      for (let colOff = 0; colOff < 2; colOff++) {
        const c = right - colOff;
        if (isFunc[r][c]) continue;
        let dark = false;
        if (bitIndex < totalBits) {
          dark =
            ((finalBytes[bitIndex >>> 3] >>> (7 - (bitIndex & 7))) & 1) === 1;
          bitIndex++;
        }
        base[r][c] = dark;
      }
    }
  }

  // 4. Evaluate all 8 masks and choose lowest ISO penalty score
  let bestModules = base;
  let bestPenalty = Number.POSITIVE_INFINITY;

  for (let mask = 0; mask < 8; mask++) {
    const candidate = base.map((row, r) =>
      row.map((val, c) => (isFunc[r][c] ? val : val !== maskBit(mask, r, c))),
    );
    applyFormatInfo(candidate, size, formatBitsM(mask));
    const penalty = computePenalty(candidate, size);
    if (penalty < bestPenalty) {
      bestPenalty = penalty;
      bestModules = candidate;
    }
  }

  return { size, modules: bestModules };
}

function applyFormatInfo(modules: boolean[][], size: number, bits: number) {
  for (let i = 0; i <= 5; i++) {
    modules[8][i] = ((bits >>> (14 - i)) & 1) === 1;
  }
  modules[8][7] = ((bits >>> 8) & 1) === 1;
  modules[8][8] = ((bits >>> 7) & 1) === 1;
  modules[7][8] = ((bits >>> 6) & 1) === 1;
  for (let i = 9; i < 15; i++) {
    modules[14 - i][8] = ((bits >>> (14 - i)) & 1) === 1;
  }
  for (let i = 0; i < 8; i++) {
    modules[8][size - 1 - i] = ((bits >>> i) & 1) === 1;
  }
  for (let i = 0; i < 7; i++) {
    modules[size - 7 + i][8] = ((bits >>> (14 - i)) & 1) === 1;
  }
}

function computePenalty(modules: boolean[][], size: number): number {
  let penalty = 0;

  // Rule 1: adjacent runs of 5+ same color
  for (let r = 0; r < size; r++) {
    let runColor = modules[r][0];
    let runLen = 1;
    for (let c = 1; c < size; c++) {
      if (modules[r][c] === runColor) {
        runLen++;
      } else {
        if (runLen >= 5) penalty += 3 + (runLen - 5);
        runColor = modules[r][c];
        runLen = 1;
      }
    }
    if (runLen >= 5) penalty += 3 + (runLen - 5);
  }
  for (let c = 0; c < size; c++) {
    let runColor = modules[0][c];
    let runLen = 1;
    for (let r = 1; r < size; r++) {
      if (modules[r][c] === runColor) {
        runLen++;
      } else {
        if (runLen >= 5) penalty += 3 + (runLen - 5);
        runColor = modules[r][c];
        runLen = 1;
      }
    }
    if (runLen >= 5) penalty += 3 + (runLen - 5);
  }

  // Rule 2: 2x2 same-color blocks
  for (let r = 0; r < size - 1; r++) {
    for (let c = 0; c < size - 1; c++) {
      const color = modules[r][c];
      if (
        color === modules[r][c + 1] &&
        color === modules[r + 1][c] &&
        color === modules[r + 1][c + 1]
      ) {
        penalty += 3;
      }
    }
  }

  // Rule 4: dark module balance
  let darkCount = 0;
  for (let r = 0; r < size; r++) {
    for (let c = 0; c < size; c++) {
      if (modules[r][c]) darkCount++;
    }
  }
  const ratio = (darkCount * 100) / (size * size);
  const k = Math.floor(Math.abs(ratio - 50) / 5);
  penalty += k * 10;

  return penalty;
}

/** Build the SVG path string (`M x y h1 v1 h-1 z`) for dark QR modules. */
export function buildQrSvgData(
  text: string,
  quietZone = 4,
): { viewBoxSize: number; pathData: string } {
  const { size, modules } = encodeQrMatrix(text);
  const viewBoxSize = size + quietZone * 2;
  const parts: string[] = [];
  for (let r = 0; r < size; r++) {
    for (let c = 0; c < size; c++) {
      if (modules[r][c]) {
        parts.push(`M${c + quietZone} ${r + quietZone}h1v1h-1z`);
      }
    }
  }
  return { viewBoxSize, pathData: parts.join("") };
}
