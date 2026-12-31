// SPDX-License-Identifier: AGPL-3.0-or-later
import { randomUUID } from "node:crypto";
import { open, rename, unlink } from "node:fs/promises";
import { dirname, join } from "node:path";
import { app, BrowserWindow, dialog, WebContentsView } from "electron";
import {
  safeExportFilename as nativeExportFilename,
  type ExportFileFormat,
} from "@myoxus/desktop-api-contract";

/** The chooser belongs to the requesting view, never the currently active window. */
export function exportSaveWindow(
  sender: Electron.WebContents,
): BrowserWindow | undefined {
  return BrowserWindow.getAllWindows().find(
    (window) =>
      !window.isDestroyed() &&
      (window.webContents === sender ||
        window.contentView.children.some(
          (view) =>
            view instanceof WebContentsView && view.webContents === sender,
        )),
  );
}

const MAX_EXPORT_BYTES = 256 * 1024 * 1024;
const filters = {
  pdf: "PDF",
  docx: "Word (.docx)",
  docm: "Word Macro-Enabled (.docm)",
  dotx: "Word Template (.dotx)",
  dotm: "Word Macro-Enabled Template (.dotm)",
  odt: "OpenDocument (.odt)",
  pptx: "PowerPoint (.pptx)",
  xlsx: "Excel (.xlsx)",
  zip: "ZIP Archive (.zip)",
} satisfies Record<ExportFileFormat, string>;

export { nativeExportFilename };

/** A failed write/closed owner leaves the previous target intact and removes staging bytes. */
export async function publishExport(
  path: string,
  bytes: Uint8Array,
  isAlive: () => boolean,
): Promise<void> {
  const temporary = join(dirname(path), `.myoxus-export-${randomUUID()}.tmp`);
  let file;
  try {
    file = await open(temporary, "wx", 0o600);
    await file.writeFile(bytes);
    await file.sync();
    await file.close();
    file = undefined;
    if (!isAlive()) throw new Error("File save window closed");
    await rename(temporary, path);
  } catch (error) {
    if (error instanceof Error && error.message === "File save window closed") {
      throw error;
    }
    throw new Error("Could not save exported file");
  } finally {
    try {
      await file?.close().catch(() => undefined);
    } finally {
      await unlink(temporary).catch(() => undefined);
    }
  }
}

export async function saveExportFile(
  sender: Electron.WebContents,
  format: ExportFileFormat,
  filename: string,
  bytes: ArrayBuffer,
): Promise<{ status: "saved" } | { status: "cancelled" }> {
  if (typeof format !== "string" || !Object.hasOwn(filters, format))
    throw new Error("Unsupported file export format");
  if (typeof filename !== "string") throw new Error("Invalid export filename");
  const window = exportSaveWindow(sender);
  if (!window || sender.isDestroyed())
    throw new Error("File save window unavailable");
  if (!(bytes instanceof ArrayBuffer)) throw new Error("Invalid file download");
  if (bytes.byteLength === 0 || bytes.byteLength > MAX_EXPORT_BYTES)
    throw new Error("Export file exceeds size limit");
  const buffer = Buffer.from(bytes);
  if (format === "pdf" && !buffer.subarray(0, 5).equals(Buffer.from("%PDF-")))
    throw new Error("Invalid PDF download");
  if (
    format !== "pdf" &&
    !buffer.subarray(0, 4).equals(Buffer.from([0x50, 0x4b, 0x03, 0x04]))
  )
    throw new Error(`Invalid ${format.toUpperCase()} download`);
  const isAlive = () =>
    !sender.isDestroyed() &&
    !window.isDestroyed() &&
    exportSaveWindow(sender) === window;
  const result = await dialog.showSaveDialog(window, {
    defaultPath: join(
      app.getPath("downloads"),
      nativeExportFilename(filename, format),
    ),
    filters: [{ name: filters[format], extensions: [format] }],
  });
  if (result.canceled) return { status: "cancelled" };
  if (!result.filePath || !isAlive())
    throw new Error("File save window closed");
  if (format === "xlsx" && !result.filePath.toLowerCase().endsWith(".xlsx"))
    throw new Error("Invalid workbook file extension");
  if (
    (format === "docx" ||
      format === "docm" ||
      format === "dotx" ||
      format === "dotm") &&
    !result.filePath.toLowerCase().endsWith(`.${format}`)
  )
    throw new Error("Invalid Word document file extension");
  await publishExport(result.filePath, buffer, isAlive);
  return { status: "saved" };
}
