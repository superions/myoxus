/**
 * Typed GraphQL/REST API hooks and download helpers for sparse Mail and
 * Standard HTML template slot overrides (`UT10-07`, `UT10-08`).
 */
import {
  adminImportTemplateSlotOverridesZipMutation,
  type AdminImportTemplateSlotOverridesZipMutation,
  adminPreviewHtmlTemplateSlotMutation,
  type AdminPreviewHtmlTemplateSlotMutation,
  adminPreviewMailTemplateSlotMutation,
  type AdminPreviewMailTemplateSlotMutation,
  adminResetAllTemplateSlotOverridesMutation,
  adminResetTemplateSlotOverrideMutation,
  adminSendMailTemplateSlotTestMutation,
  adminTemplateSlotContentQuery,
  type AdminTemplateSlotContentQuery,
  adminTemplateSlotOverridesQuery,
  type AdminTemplateSlotOverridesQuery,
  adminUpsertTemplateSlotOverrideMutation,
  TemplateSlotScope,
} from "@myoxus/graphql";
import type { useI18n } from "@myoxus/i18n";
import { downloadBlob, notify } from "@myoxus/ui-facade";

import { fetchTemplateSlotsExport } from "../../../api/download-api";
import { useMutation } from "../../../use-mutation";
import { gqlFetcher, useQuery } from "../../../use-query";
import {
  parseTemplateExportFilename,
  readTemplateExportError,
} from "../status-models";

export type TemplateSlotDiagnostic =
  AdminTemplateSlotOverridesQuery["admin"]["templateSlotOverrides"][number];

export type TemplateSlotContent =
  AdminTemplateSlotContentQuery["admin"]["templateSlotContent"];

export type TemplateSlotZipImportResult =
  AdminImportTemplateSlotOverridesZipMutation["admin"]["importTemplateSlotOverridesZip"];

export type MailTemplateSlotPreview =
  AdminPreviewMailTemplateSlotMutation["admin"]["previewMailTemplateSlot"];

export type HtmlTemplateSlotPreview =
  AdminPreviewHtmlTemplateSlotMutation["admin"]["previewHtmlTemplateSlot"];

export function useTemplateSlotOverridesQuery(scope: TemplateSlotScope) {
  const response = useQuery({
    query: adminTemplateSlotOverridesQuery,
    variables: { scope },
  });
  return {
    ...response,
    slots: response.data?.admin?.templateSlotOverrides ?? [],
  };
}

export function useTemplateSlotContentQuery(
  scope: TemplateSlotScope,
  slotPath: string | null,
) {
  const response = useQuery(
    slotPath
      ? {
          query: adminTemplateSlotContentQuery,
          variables: { scope, slotPath },
        }
      : undefined,
  );
  return {
    ...response,
    content: response.data?.admin?.templateSlotContent ?? null,
  };
}

export function useUpsertTemplateSlotOverrideMutation() {
  return useMutation({ mutation: adminUpsertTemplateSlotOverrideMutation });
}

export function useImportTemplateSlotOverridesZipMutation() {
  return useMutation({ mutation: adminImportTemplateSlotOverridesZipMutation });
}

export function useResetTemplateSlotOverrideMutation() {
  return useMutation({ mutation: adminResetTemplateSlotOverrideMutation });
}

export function useResetAllTemplateSlotOverridesMutation() {
  return useMutation({ mutation: adminResetAllTemplateSlotOverridesMutation });
}

export function usePreviewMailTemplateSlotMutation() {
  return useMutation({ mutation: adminPreviewMailTemplateSlotMutation });
}

export function usePreviewHtmlTemplateSlotMutation() {
  return useMutation({ mutation: adminPreviewHtmlTemplateSlotMutation });
}

export function useSendMailTemplateSlotTestMutation() {
  return useMutation({ mutation: adminSendMailTemplateSlotTestMutation });
}

export async function fetchSlotContentOnce(
  scope: TemplateSlotScope,
  slotPath: string,
): Promise<TemplateSlotContent> {
  const data = await gqlFetcher({
    query: adminTemplateSlotContentQuery,
    variables: { scope, slotPath },
  });
  return data.admin.templateSlotContent;
}

export function downloadSlotContentFile(slotPath: string, content: string): void {
  const filename = slotPath.replace(/\//g, "-");
  const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
  downloadBlob(blob, filename);
}

export async function exportTemplateSlotsZip(
  scope: TemplateSlotScope,
  variant: "system" | "effective",
  i18n: ReturnType<typeof useI18n>,
): Promise<void> {
  const scopeSlug = scope === TemplateSlotScope.MAIL ? "mail" : "html";
  try {
    const response = await fetchTemplateSlotsExport(scopeSlug, variant);
    if (!response.ok) {
      throw new Error(await readTemplateExportError(response));
    }
    const blob = await response.blob();
    const filename =
      parseTemplateExportFilename(
        response.headers.get("content-disposition"),
      ) ?? `myoxus-${scopeSlug}-templates-${variant}.zip`;
    downloadBlob(blob, filename);
    notify.success({ title: i18n.t("admin.templates.slots.toast.exported") });
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    notify.error({
      title: i18n.t("admin.templates.slots.toast.export-failed"),
      message,
    });
  }
}
