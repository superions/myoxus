// SPDX-License-Identifier: AGPL-3.0-or-later
import type { ExportFileFormat } from "./handlers";

const MAX_FILENAME_INPUT_CHARS = 1024;

export function safeExportFilename(
  filename: string,
  format: ExportFileFormat,
): string {
  const input =
    typeof filename === "string"
      ? filename.slice(0, MAX_FILENAME_INPUT_CHARS)
      : "";
  const extension = "." + format;
  const stem = input.toLowerCase().endsWith(extension)
    ? input.slice(0, -extension.length)
    : input;
  const base = stem
    .replace(/[\p{Cc}\p{Cf}/\\?%*:|"<>]/gu, "-")
    .replace(/^[. ]+|[. ]+$/g, "");
  const safe = /^(con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(?:\.|$)/i.test(base)
    ? `_${base}`
    : base;
  const encoder = new TextEncoder();
  let bounded = "";
  for (const character of safe) {
    if (encoder.encode(bounded + character).length > 240) break;
    bounded += character;
  }
  return `${bounded || "export"}.${format}`;
}
