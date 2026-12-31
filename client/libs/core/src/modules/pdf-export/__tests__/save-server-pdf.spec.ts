/** @vitest-environment happy-dom */
import { afterEach, expect, test, vi } from "vitest";
const mocks = vi.hoisted(() => ({
  save: vi.fn(),
  saveExport: vi.fn(),
  modern: true,
  download: vi.fn(),
}));
vi.mock("@myoxus/desktop-api-contract/bridge", () => ({
  getDesktopBridge: () => ({
    apis: {
      ui: {
        savePdf: mocks.save,
        saveExportFile: mocks.modern ? mocks.saveExport : undefined,
      },
    },
  }),
}));
vi.mock("@virgultum/editor/interchange", () => ({
  download: mocks.download,
}));
import {
  runServerXlsxExport,
  WorkbookSaveError,
} from "../../file-export/run-server-xlsx-export";
import { saveServerPdf } from "../save-server-pdf";
import {
  DOCM_MIME,
  DOCX_MIME,
  DOTM_MIME,
  DOTX_MIME,
  XLSX_MIME,
  ODT_MIME,
  deliverExportBlob,
  NativeFileExportUnavailable,
} from "../../file-export/deliver-file";
import { I18n } from "@myoxus/i18n";
const original = BUILD_CONFIG.isElectron;
afterEach(() => {
  BUILD_CONFIG.isElectron = original;
  vi.clearAllMocks();
  mocks.modern = true;
});

test("Word delivery checks MIME and package signature before any file action", async () => {
  BUILD_CONFIG.isElectron = false;
  const bytes = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 1, 2]).buffer;
  const blob = new Blob([bytes], { type: DOCX_MIME });
  expect(await deliverExportBlob(blob, "Überblick.docx", "docx")).toBe(
    "provided",
  );
  expect(mocks.download).toHaveBeenCalledWith(blob, "Überblick.docx");
  mocks.download.mockClear();
  await expect(
    deliverExportBlob(
      new Blob([bytes], { type: "text/html" }),
      "bad.docx",
      "docx",
    ),
  ).rejects.toThrow("MIME");
  await expect(
    deliverExportBlob(
      new Blob(["<html>"], { type: DOCX_MIME }),
      "bad.docx",
      "docx",
    ),
  ).rejects.toThrow("signature");
  expect(mocks.download).not.toHaveBeenCalled();
  expect(mocks.saveExport).not.toHaveBeenCalled();
});

test("Word uses its closed native operation and never falls back to PDF on older clients", async () => {
  BUILD_CONFIG.isElectron = true;
  const bytes = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 1, 2]).buffer;
  const blob = new Blob([bytes], { type: DOCX_MIME });
  mocks.saveExport.mockResolvedValue({ status: "cancelled" });
  expect(await deliverExportBlob(blob, "東京.docx", "docx")).toBe("cancelled");
  expect(mocks.saveExport).toHaveBeenCalledWith("docx", "東京.docx", bytes);
  mocks.modern = false;
  await expect(
    deliverExportBlob(blob, "東京.docx", "docx"),
  ).rejects.toBeInstanceOf(NativeFileExportUnavailable);
  expect(mocks.saveExport).toHaveBeenCalledTimes(1);
  expect(mocks.save).not.toHaveBeenCalled();
  expect(mocks.download).not.toHaveBeenCalled();
});

test("OpenDocument (.odt) delivery checks MIME/signature and uses ui.saveExportFile in Electron", async () => {
  BUILD_CONFIG.isElectron = false;
  const bytes = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 9, 8]).buffer;
  const blob = new Blob([bytes], { type: ODT_MIME });
  expect(await deliverExportBlob(blob, "Bericht.odt", "odt")).toBe("provided");
  expect(mocks.download).toHaveBeenCalledWith(blob, "Bericht.odt");
  mocks.download.mockClear();

  await expect(
    deliverExportBlob(
      new Blob([bytes], { type: DOCX_MIME }),
      "wrong-mime.odt",
      "odt",
    ),
  ).rejects.toThrow("Invalid ODT download MIME type");
  await expect(
    deliverExportBlob(
      new Blob(["<html>"], { type: ODT_MIME }),
      "bad-sig.odt",
      "odt",
    ),
  ).rejects.toThrow("Invalid ODT download signature");

  BUILD_CONFIG.isElectron = true;
  mocks.saveExport.mockResolvedValue({ status: "saved" });
  expect(await deliverExportBlob(blob, "Bericht.odt", "odt")).toBe("saved");
  expect(mocks.saveExport).toHaveBeenCalledWith("odt", "Bericht.odt", bytes);
  mocks.modern = false;
  await expect(
    deliverExportBlob(blob, "Bericht.odt", "odt"),
  ).rejects.toBeInstanceOf(NativeFileExportUnavailable);
  expect(mocks.save).not.toHaveBeenCalled();
});

test("uses the owning session and passes exact complete bytes to Main", async () => {
  BUILD_CONFIG.isElectron = true;
  const bytes = new TextEncoder().encode("%PDF-1.7\ncontent\n%%EOF").buffer;
  const fetch = vi.fn().mockResolvedValue({
    ok: true,
    blob: async () => ({ arrayBuffer: async () => bytes }),
  });
  mocks.save.mockResolvedValue({ status: "saved" });
  expect(
    await saveServerPdf({ fetch }, "/api/pdf-export/job/download", "東京.pdf"),
  ).toBe(true);
  expect(fetch).toHaveBeenCalledWith("/api/pdf-export/job/download", {
    credentials: "include",
  });
  expect(mocks.save).toHaveBeenCalledWith("東京.pdf", bytes);
  expect(mocks.download).not.toHaveBeenCalled();
});
test("cancel is neutral and denied downloads never reach the native chooser", async () => {
  BUILD_CONFIG.isElectron = true;
  mocks.save.mockResolvedValue({ status: "cancelled" });
  const fetch = vi.fn().mockResolvedValue({
    ok: true,
    blob: async () => ({ arrayBuffer: async () => new ArrayBuffer(8) }),
  });
  expect(
    await saveServerPdf({ fetch }, "/api/pdf-export/job/download", "x.pdf"),
  ).toBe(false);
  mocks.save.mockClear();
  const deniedBlob = vi.fn();
  fetch.mockResolvedValue({ ok: false, status: 403, blob: deniedBlob });
  await expect(
    saveServerPdf({ fetch }, "/api/pdf-export/job/download", "x.pdf"),
  ).rejects.toThrow(I18n.t("com.myoxus.pdf-export.dialog.error.failed"));
  expect(deniedBlob).not.toHaveBeenCalled();
  expect(mocks.save).not.toHaveBeenCalled();
});

test("workbook delivery binds each request to the selected document revision", async () => {
  const bytes = Uint8Array.from([0x50, 0x4b, 0x03, 0x04, 0, 0xff]);
  const fetch = vi.fn(
    async () =>
      new Response(bytes, {
        headers: {
          "content-type": XLSX_MIME,
          "x-myoxus-workbook-revision": "snapshot",
          "content-disposition":
            "attachment; filename*=UTF-8''%E6%9D%B1%E4%BA%AC.xlsx",
        },
      }),
  );
  BUILD_CONFIG.isElectron = false;
  await expect(
    runServerXlsxExport({ fetch }, "w", "d", {
      selection: "current",
      revisionId: "other",
    }),
  ).rejects.toMatchObject({ status: 409 });
  expect(fetch).toHaveBeenCalledWith(
    "/api/workspaces/w/docs/d/export/xlsx",
    expect.objectContaining({
      body: JSON.stringify({ selection: "current", expectedHead: "other" }),
    }),
  );
  expect(mocks.download).not.toHaveBeenCalled();
  const acknowledgement = Promise.withResolvers<string | undefined>();
  const pending = runServerXlsxExport({ fetch }, "w", "d", {
    selection: "current",
    revisionId: "draft-base",
    acknowledgement: acknowledgement.promise,
  });
  await Promise.resolve();
  expect(fetch).toHaveBeenCalledTimes(1);
  acknowledgement.resolve(undefined);
  await expect(pending).resolves.toMatchObject({ outcome: "cancelled" });
  expect(fetch).toHaveBeenCalledTimes(1);
  expect(mocks.download).not.toHaveBeenCalled();
  await runServerXlsxExport({ fetch }, "w", "d", { selection: "original" });
  expect(mocks.download).toHaveBeenCalledWith(
    expect.any(Blob),
    "Original - 東京.xlsx",
  );
  expect(await mocks.download.mock.calls[0][0].arrayBuffer()).toEqual(
    bytes.buffer,
  );
  await runServerXlsxExport({ fetch }, "w", "d", {
    selection: "current",
    revisionId: "draft-base",
    acknowledgement: Promise.resolve("snapshot"),
  });
  expect(fetch).toHaveBeenLastCalledWith(
    "/api/workspaces/w/docs/d/export/xlsx",
    expect.objectContaining({
      body: JSON.stringify({ selection: "current", expectedHead: "snapshot" }),
    }),
  );
  expect(mocks.download).toHaveBeenLastCalledWith(
    expect.any(Blob),
    "東京.xlsx",
  );
  BUILD_CONFIG.isElectron = true;
  const history = () =>
    runServerXlsxExport({ fetch }, "w", "d", {
      selection: "history",
      historyId: "31",
      revisionId: "snapshot",
    });
  mocks.saveExport
    .mockRejectedValueOnce(new Error("write failed"))
    .mockResolvedValueOnce({ status: "cancelled" });
  await expect(history()).rejects.toBeInstanceOf(WorkbookSaveError);
  await expect(history()).resolves.toMatchObject({ outcome: "cancelled" });
  expect(fetch).toHaveBeenLastCalledWith(
    "/api/workspaces/w/docs/d/export/xlsx",
    expect.objectContaining({
      body: JSON.stringify({ selection: "history", historyId: "31" }),
    }),
  );
  expect(mocks.saveExport).toHaveBeenCalledWith(
    "xlsx",
    "v31 - 東京.xlsx",
    bytes.buffer,
  );
  expect(mocks.download).toHaveBeenCalledTimes(2);
  expect(mocks.save).not.toHaveBeenCalled();
});

test("Word macro and template flavors accept canonical mixed-case MIME types", async () => {
  BUILD_CONFIG.isElectron = false;
  const bytes = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 7, 8]).buffer;
  for (const [format, mime] of [
    ["docm", DOCM_MIME],
    ["dotx", DOTX_MIME],
    ["dotm", DOTM_MIME],
  ] as const) {
    const blob = new Blob([bytes], { type: mime });
    expect(await deliverExportBlob(blob, `sample.${format}`, format)).toBe(
      "provided",
    );
    expect(mocks.download).toHaveBeenLastCalledWith(blob, `sample.${format}`);
  }
});
