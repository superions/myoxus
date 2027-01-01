/**
 * Shared ZIP export helper for PDF templates (`GET /api/admin/pdf-templates/export/:id`).
 */
import type { useI18n } from "@myoxus/i18n";
import { downloadBlob, notify } from "@myoxus/ui-facade";

import { fetchPdfTemplateExport } from "../../api/download-api";
import {
  parseTemplateExportFilename,
  readTemplateExportError,
} from "../templates/status-models";
import type { PdfTemplateViewModel } from "./format-adapters";
import { logPdfExportUiEvent } from "./logging";

export async function exportPdfTemplateZip(
  template: Pick<PdfTemplateViewModel, "id" | "slug" | "version">,
  i18n: ReturnType<typeof useI18n>,
): Promise<void> {
  try {
    const response = await fetchPdfTemplateExport(template.id);
    if (!response.ok) {
      throw new Error(await readTemplateExportError(response));
    }
    const blob = await response.blob();
    const filename =
      parseTemplateExportFilename(
        response.headers.get("content-disposition"),
      ) ?? `${template.slug}-${template.version}.zip`;
    downloadBlob(blob, filename);
    logPdfExportUiEvent("template.export.completed", {
      templateId: template.id,
      slug: template.slug,
    });
    notify.success({ title: i18n.t("admin.pdf-export.export.success") });
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    logPdfExportUiEvent(
      "template.export.failed",
      { templateId: template.id, slug: template.slug, error: message },
      "error",
    );
    notify.error({
      title: i18n.t("admin.pdf-export.export.failed"),
      message,
    });
  }
}
