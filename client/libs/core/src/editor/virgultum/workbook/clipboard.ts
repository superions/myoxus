// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type { ClipboardData } from "@virgultum/content/workbook";

/** Call from an explicit user gesture. Never read or install global
 * clipboard listeners on behalf of an inactive workbench view. */
export async function writeCells(data: Promise<ClipboardData>) {
  const blob = (field: keyof ClipboardData, type: string) =>
    data.then((d) => new Blob([d[field]], { type }));
  // Observe each conversion even when permission or construction fails
  // before the browser starts consuming the deferred ClipboardItem.
  const text = blob("text", "text/plain"),
    html = blob("html", "text/html");
  const write = async () =>
    navigator.clipboard.write([
      new ClipboardItem({ "text/plain": text, "text/html": html }),
    ]);
  await Promise.all([text, html, write()]);
}
export async function readCells() {
  const item = (await navigator.clipboard.read()).find((i) =>
    i.types.includes("text/plain"),
  );
  if (!item) throw new Error("No tabular text");
  const text = await (await item.getType("text/plain")).text();
  const html = item.types.includes("text/html")
    ? await (await item.getType("text/html")).text()
    : "";
  return { text, html };
}
