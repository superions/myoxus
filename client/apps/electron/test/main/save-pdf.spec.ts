// SPDX-License-Identifier: AGPL-3.0-or-later
import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, test, vi } from "vitest";
const mocks = vi.hoisted(() => ({ windows: [] as any[], dialog: vi.fn() }));
vi.mock("electron", () => ({
  app: { getPath: () => "/downloads" },
  BrowserWindow: { getAllWindows: () => mocks.windows },
  WebContentsView: class WebContentsView {},
  dialog: { showSaveDialog: mocks.dialog },
}));
import {
  nativeExportFilename,
  publishExport,
  saveExportFile,
} from "../../src/main/ui/save-file-export";
import { savePdf } from "../../src/main/ui/save-pdf";
let directory: string | undefined;
afterEach(async () => {
  if (directory) await rm(directory, { recursive: true, force: true });
  directory = undefined;
  mocks.windows = [];
  vi.clearAllMocks();
});
test("retains Unicode with bounded safe filenames", () => {
  expect(nativeExportFilename("Überblick/東京:2026.pdf", "pdf")).toBe(
    "Überblick-東京-2026.pdf",
  );
  expect(nativeExportFilename("CON.pdf", "pdf")).toBe("_CON.pdf");
  expect(nativeExportFilename("Überblick/東京:2026.docx", "docx")).toBe(
    "Überblick-東京-2026.docx",
  );
  expect(nativeExportFilename("Überblick/東京:2026.odt", "odt")).toBe(
    "Überblick-東京-2026.odt",
  );
  expect(
    Buffer.byteLength(nativeExportFilename("東京".repeat(100), "pdf")),
  ).toBeLessThanOrEqual(244);
});
test("atomically publishes complete bytes without staging residue", async () => {
  directory = await mkdtemp(join(tmpdir(), "myoxus-pdf-"));
  const target = join(directory, "Überblick.docx");
  await writeFile(target, "previous");
  const bytes = Uint8Array.from([0x50, 0x4b, 0x03, 0x04, 1, 2]);
  const sender = { isDestroyed: () => false } as Electron.WebContents;
  mocks.windows = [{ webContents: sender, isDestroyed: () => false }];
  mocks.dialog.mockResolvedValue({ canceled: false, filePath: target });
  expect(
    await saveExportFile(sender, "docx", "Überblick.docx", bytes.buffer),
  ).toEqual({ status: "saved" });
  expect(await readFile(target)).toEqual(Buffer.from(bytes));
  expect(await readdir(directory)).toEqual(["Überblick.docx"]);
  expect(mocks.dialog).toHaveBeenCalledWith(
    mocks.windows[0],
    expect.objectContaining({
      filters: [{ name: "Word (.docx)", extensions: ["docx"] }],
    }),
  );

  const odtTarget = join(directory, "Bericht.odt");
  mocks.dialog.mockResolvedValue({ canceled: false, filePath: odtTarget });
  expect(
    await saveExportFile(sender, "odt", "Bericht.odt", bytes.buffer),
  ).toEqual({ status: "saved" });
  expect(await readFile(odtTarget)).toEqual(Buffer.from(bytes));
  expect(mocks.dialog).toHaveBeenCalledWith(
    mocks.windows[0],
    expect.objectContaining({
      defaultPath: join("/downloads", "Bericht.odt"),
      filters: [{ name: "OpenDocument (.odt)", extensions: ["odt"] }],
    }),
  );
});
test("closed owners preserve the previous target and clean staging files", async () => {
  directory = await mkdtemp(join(tmpdir(), "myoxus-pdf-"));
  const target = join(directory, "previous.pdf");
  await writeFile(target, "previous");
  await expect(
    publishExport(target, Buffer.from("%PDF-1.7"), () => false),
  ).rejects.toThrow("window closed");
  expect(await readFile(target, "utf8")).toBe("previous");
  expect(await readdir(directory)).toEqual(["previous.pdf"]);
});
test("failed publication removes the temporary file", async () => {
  directory = await mkdtemp(join(tmpdir(), "myoxus-pdf-"));
  await expect(
    publishExport(directory, Buffer.from("%PDF-1.7"), () => true),
  ).rejects.toThrow();
  expect(await readdir(directory)).toEqual([]);
});

test("invalid packages and open-ended formats never reach the chooser", async () => {
  const sender = { isDestroyed: () => false } as Electron.WebContents;
  mocks.windows = [{ webContents: sender, isDestroyed: () => false }];
  const invalid = new TextEncoder().encode(
    "<html>not a document</html>",
  ).buffer;
  await expect(savePdf(sender, "bad.pdf", invalid)).rejects.toThrow(
    "Invalid PDF",
  );
  await expect(
    saveExportFile(sender, "docx", "bad.docx", invalid),
  ).rejects.toThrow("Invalid DOCX");
  await expect(
    saveExportFile(sender, "odt", "bad.odt", invalid),
  ).rejects.toThrow("Invalid ODT");
  await expect(
    saveExportFile(sender, "xlsx", "bad.xlsx", invalid),
  ).rejects.toThrow("Invalid XLSX");
  await expect(
    saveExportFile(sender, "exe" as "docx", "bad.exe", invalid),
  ).rejects.toThrow("Unsupported");
  expect(mocks.dialog).not.toHaveBeenCalled();
});
test("cancellation writes nothing and the dialog uses its requesting window", async () => {
  const sender = { isDestroyed: () => false } as Electron.WebContents;
  const owner = { webContents: sender, isDestroyed: () => false };
  mocks.windows = [
    {
      webContents: {},
      isDestroyed: () => false,
      contentView: { children: [] },
    },
    owner,
  ];
  mocks.dialog.mockResolvedValue({ canceled: true });
  expect(
    await savePdf(
      sender,
      "東京.pdf",
      new TextEncoder().encode("%PDF-1.7").buffer,
    ),
  ).toEqual({ status: "cancelled" });
  expect(mocks.dialog).toHaveBeenCalledWith(
    owner,
    expect.objectContaining({ defaultPath: "/downloads/東京.pdf" }),
  );
});

test("foreign requesters cannot use another window's dialog", async () => {
  const sender = { isDestroyed: () => false } as Electron.WebContents;
  await expect(savePdf(sender, "x.pdf", new ArrayBuffer(0))).rejects.toThrow(
    "window unavailable",
  );
  expect(mocks.dialog).not.toHaveBeenCalled();
});

test("nativeExportFilename strips bidi format controls and saveExportFile sanitizes fs errors and caps size", async () => {
  expect(nativeExportFilename("report\u202Efdp.odt", "odt")).toBe(
    "report-fdp.odt",
  );

  const sender = { isDestroyed: () => false } as Electron.WebContents;
  mocks.windows = [{ webContents: sender, isDestroyed: () => false }];

  // Empty payload fails closed before opening the chooser.
  await expect(
    saveExportFile(sender, "odt", "empty.odt", new ArrayBuffer(0)),
  ).rejects.toThrow("size limit");
  expect(mocks.dialog).not.toHaveBeenCalled();

  // Publication failures never leak local host filesystem paths across IPC.
  directory = await mkdtemp(join(tmpdir(), "myoxus-sanitize-"));
  await expect(
    publishExport(directory, Buffer.from("%PDF-1.7"), () => true),
  ).rejects.toThrow("Could not save exported file");
});

test("Excel cancellation and incompatible targets preserve the file until a successful retry", async () => {
  directory = await mkdtemp(join(tmpdir(), "myoxus-xlsx-"));
  const target = join(directory, "book.xlsx");
  await writeFile(target, "previous");
  const sender = { isDestroyed: () => false } as Electron.WebContents;
  mocks.windows = [{ webContents: sender, isDestroyed: () => false }];
  const bytes = Uint8Array.from([0x50, 0x4b, 0x03, 0x04, 0, 0xff]);
  const save = () => saveExportFile(sender, "xlsx", "CON.XLSX", bytes.buffer);
  mocks.dialog
    .mockResolvedValueOnce({ canceled: true, filePath: target })
    .mockResolvedValueOnce({ canceled: false, filePath: target + ".exe" })
    .mockResolvedValueOnce({
      canceled: false,
      filePath: join(target, "book.xlsx"),
    })
    .mockResolvedValueOnce({ canceled: false, filePath: target });
  expect(await save()).toEqual({ status: "cancelled" });
  expect(mocks.dialog).toHaveBeenCalledWith(mocks.windows[0], {
    defaultPath: join("/downloads", "_CON.xlsx"),
    filters: [{ name: "Excel (.xlsx)", extensions: ["xlsx"] }],
  });
  await expect(save()).rejects.toThrow("extension");
  await expect(save()).rejects.toThrow("Could not save");
  expect(await readFile(target, "utf8")).toBe("previous");
  expect(await save()).toEqual({ status: "saved" });
  expect(await readFile(target)).toEqual(Buffer.from(bytes));
  expect(await readdir(directory)).toEqual(["book.xlsx"]);
});

test("Word package flavors enforce matching extensions and filters", async () => {
  directory = await mkdtemp(join(tmpdir(), "myoxus-word-flavors-"));
  const sender = { isDestroyed: () => false } as Electron.WebContents;
  mocks.windows = [{ webContents: sender, isDestroyed: () => false }];
  const bytes = Uint8Array.from([0x50, 0x4b, 0x03, 0x04, 1, 2]);
  for (const [format, label] of [
    ["docm", "Word Macro-Enabled (.docm)"],
    ["dotx", "Word Template (.dotx)"],
    ["dotm", "Word Macro-Enabled Template (.dotm)"],
  ] as const) {
    const target = join(directory, `doc.${format}`);
    mocks.dialog
      .mockResolvedValueOnce({ canceled: false, filePath: `${target}.exe` })
      .mockResolvedValueOnce({ canceled: false, filePath: target });
    await expect(
      saveExportFile(sender, format, `doc.${format}`, bytes.buffer),
    ).rejects.toThrow("Invalid Word document file extension");
    expect(
      await saveExportFile(sender, format, `doc.${format}`, bytes.buffer),
    ).toEqual({ status: "saved" });
    expect(mocks.dialog).toHaveBeenLastCalledWith(mocks.windows[0], {
      defaultPath: join("/downloads", `doc.${format}`),
      filters: [{ name: label, extensions: [format] }],
    });
    expect(await readFile(target)).toEqual(Buffer.from(bytes));
  }
});
