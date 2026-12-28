import {
  type DocumentMetadataFieldsFragment,
  type DocumentMetadataValidationFieldsFragment,
  type GraphQLQuery,
} from "@myoxus/graphql";
import type { I18nFuncs, useI18n } from "@myoxus/i18n";

export const workspacePdfExportSettingsQuery = {
  id: "workspacePdfExportSettings",
  op: "workspacePdfExportSettings",
  query: `query workspacePdfExportSettings($workspaceId: ID!) {
    availablePdfTemplates(workspaceId: $workspaceId) {
      id
      slug
      name
      version
      schemaVersion
      isDefault
      capabilities
      inputsSchema
    }
    pdfExportSettings(workspaceId: $workspaceId) {
      workspaceId
      defaultTemplateId
      defaultLocale
      defaultPaperSize
      defaultColorProfile
      defaultImageQuality
      ligaturesEnabled
    }
    documentBrandingProfile(workspaceId: $workspaceId) {
      workspaceId
      logoLargeBlob
      logoSmallBlob
      footerText
      brandColorPrimary
      brandColorAccent
    }
  }`,
} satisfies GraphQLQuery;

export const documentPdfExportHistoryQuery = {
  id: "documentPdfExportHistory",
  op: "documentPdfExportHistory",
  query: `query documentPdfExportHistory($workspaceId: String!, $docId: String!, $limit: Int) {
    documentPdfExportHistory(workspaceId: $workspaceId, docId: $docId, limit: $limit) {
      id
      workspaceId
      docId
      templateId
      status
      downloadUrl
      errorClass
      errorDetail
      renderInputs
      pageCount
      createdAt
      startedAt
      finishedAt
      expiresAt
      unmappedFontFamilies
    }
}`,
} satisfies GraphQLQuery;

export type PdfTemplateCapability = {
  kind?: string;
  values?: string[];
  default?: unknown;
  min_items?: number;
  max_items?: number;
};

export type PdfTemplateCapabilities = Record<string, PdfTemplateCapability>;

export interface PdfTemplateInputsSchemaProperty {
  type?: string | string[];
  enum?: unknown[];
  default?: unknown;
  pattern?: string;
  format?: string;
  items?: PdfTemplateInputsSchemaProperty;
}

export interface PdfTemplateInputsSchema {
  type?: string;
  required?: string[];
  properties?: Record<string, PdfTemplateInputsSchemaProperty>;
}

export interface PdfTemplateOption {
  id: string;
  slug: string;
  name: string;
  version: string;
  schemaVersion: string;
  capabilities: PdfTemplateCapabilities;
  inputsSchema?: PdfTemplateInputsSchema | null;
  isDefault: boolean;
}

/** Localizes the built-in default PDF template label while preserving custom admin-authored names. */
export function resolvePdfTemplateDisplayName(
  template: Pick<PdfTemplateOption, "id" | "slug" | "name">,
  defaultLabel: string,
): string {
  const normalizedName = template.name.trim();
  const isBuiltinDefault =
    template.slug === "default" || template.id === "default";
  if (
    isBuiltinDefault &&
    (!normalizedName || normalizedName.toLowerCase() === "default")
  ) {
    return defaultLabel;
  }
  return normalizedName || defaultLabel;
}

type PdfI18n = ReturnType<typeof useI18n>;

const PDF_LOCALE_OPTION_KEYS: Record<string, keyof I18nFuncs> = {
  ar: "com.myoxus.locale.option.ar",
  ca: "com.myoxus.locale.option.ca",
  cs: "com.myoxus.locale.option.cs",
  de: "com.myoxus.locale.option.de",
  "el-gr": "com.myoxus.locale.option.el-GR",
  en: "com.myoxus.locale.option.en",
  es: "com.myoxus.locale.option.es",
  "es-ar": "com.myoxus.locale.option.es-AR",
  "es-cl": "com.myoxus.locale.option.es-CL",
  fa: "com.myoxus.locale.option.fa",
  fr: "com.myoxus.locale.option.fr",
  hr: "com.myoxus.locale.option.hr",
  hu: "com.myoxus.locale.option.hu",
  it: "com.myoxus.locale.option.it",
  ja: "com.myoxus.locale.option.ja",
  ko: "com.myoxus.locale.option.ko",
  "nb-no": "com.myoxus.locale.option.nb-NO",
  nl: "com.myoxus.locale.option.nl",
  pl: "com.myoxus.locale.option.pl",
  "pt-br": "com.myoxus.locale.option.pt-BR",
  ro: "com.myoxus.locale.option.ro",
  ru: "com.myoxus.locale.option.ru",
  sk: "com.myoxus.locale.option.sk",
  sr: "com.myoxus.locale.option.sr",
  "sv-se": "com.myoxus.locale.option.sv-SE",
  uk: "com.myoxus.locale.option.uk",
  "zh-hans": "com.myoxus.locale.option.zh-Hans",
  "zh-hant": "com.myoxus.locale.option.zh-Hant",
};

function translatePdfOptionKey(t: PdfI18n, key: keyof I18nFuncs): string {
  if (typeof t.t === "function") {
    return t.t(key);
  }
  const fn = t[key] as (() => string) | undefined;
  return typeof fn === "function" ? fn() : key;
}

/**
 * Formats a PDF export locale code (e.g. `de`, `en`, `fr`, `de-DE`) into a
 * localized language name via `@myoxus/i18n`, falling back to `Intl.DisplayNames`.
 */
export function formatPdfLocaleOption(locale: string, t: PdfI18n): string {
  const trimmed = locale.trim();
  if (!trimmed) return "";

  const normalized = trimmed.toLowerCase();
  const exactKey = PDF_LOCALE_OPTION_KEYS[normalized];
  if (exactKey) {
    const translated = translatePdfOptionKey(t, exactKey);
    if (translated && translated !== exactKey) {
      return translated;
    }
  }

  // Try Intl.DisplayNames before collapsing regional/script subtags (e.g. es-MX)
  // onto their base language so shipped `es` + `es-MX` templates stay distinct.
  try {
    const displayNames = new Intl.DisplayNames([t.language || "en"], {
      type: "language",
    });
    const formatted = displayNames.of(trimmed);
    if (formatted && formatted.toLowerCase() !== normalized) {
      return formatted;
    }
  } catch {
    // Fall back to base language key or raw locale tag when Intl rejects a custom code.
  }

  const baseTag = normalized.split("-")[0] ?? normalized;
  const baseKey = PDF_LOCALE_OPTION_KEYS[baseTag];
  if (baseKey) {
    const translated = translatePdfOptionKey(t, baseKey);
    if (translated && translated !== baseKey) {
      return translated;
    }
  }
  return trimmed;
}

/** Formats a PDF image-quality enum (`low`, `med`, `high`, `lossless`) via `@myoxus/i18n`. */
export function formatPdfImageQualityOption(
  quality: string,
  t: PdfI18n,
): string {
  switch (quality.trim().toLowerCase()) {
    case "low":
      return translatePdfOptionKey(
        t,
        "com.myoxus.pdf-export.dialog.option.image-quality.low",
      );
    case "med":
    case "medium":
      return translatePdfOptionKey(
        t,
        "com.myoxus.pdf-export.dialog.option.image-quality.med",
      );
    case "high":
      return translatePdfOptionKey(
        t,
        "com.myoxus.pdf-export.dialog.option.image-quality.high",
      );
    case "lossless":
      return translatePdfOptionKey(
        t,
        "com.myoxus.pdf-export.dialog.option.image-quality.lossless",
      );
    default:
      return quality;
  }
}

export interface PdfExportSettings {
  workspaceId: string;
  defaultTemplateId: string | null;
  defaultLocale: string | null;
  defaultPaperSize: string | null;
  defaultColorProfile: string | null;
  defaultImageQuality: string | null;
  ligaturesEnabled: boolean;
}

export interface DocumentBrandingProfile {
  workspaceId: string;
  logoLargeBlob: string | null;
  logoSmallBlob: string | null;
  footerText: string | null;
  brandColorPrimary: string | null;
  brandColorAccent: string | null;
}

export interface PdfExportDialogBootstrap {
  availablePdfTemplates: PdfTemplateOption[];
  pdfExportSettings: PdfExportSettings;
  documentBrandingProfile: DocumentBrandingProfile;
  documentVersioningSettings: PdfDocumentVersioningSettings;
  documentVersions: PdfDocumentVersionOption[];
  documentMetadataValidation: DocumentMetadataValidationFieldsFragment;
  documentMetadata: DocumentMetadataFieldsFragment;
}

export type WorkspacePdfExportSettingsBootstrap = Pick<
  PdfExportDialogBootstrap,
  "availablePdfTemplates" | "pdfExportSettings" | "documentBrandingProfile"
>;

export interface PdfDocumentVersioningSettings {
  docId: string;
  enabled: boolean;
  retentionCount: number;
  autoVersionOn: string[];
}

export interface PdfDocumentVersionOption {
  id: string;
  label: string;
  description: string | null;
  createdAt: string;
  isPinned: boolean;
}

export interface PdfExportDialogFormValue {
  locale?: string;
  paperSize?: string;
  orientation?: string;
  imageQuality?: string;
  /** New dialogs select pdfa-2u; standard explicitly selects Tagged PDF 1.7. */
  complianceProfile?: string;
  coverPage?: boolean;
  tocBehavior?: string;
  footerStyle?: string;
  pageNumbering?: string;
  colorVariant?: string;

  confidentialityLabel?: string;
  typedInputs?: unknown;
}

export interface PdfExportHistoryEntry {
  id: string;
  workspaceId: string;
  docId: string;
  templateId: string;
  status: "queued" | "running" | "done" | "failed" | string;
  downloadUrl: string | null;
  errorClass: string | null;
  errorDetail: string | null;
  renderInputs: Record<string, unknown>;
  pageCount: number | null;
  createdAt: string;
  startedAt: string | null;
  finishedAt: string | null;
  expiresAt: string | null;
  unmappedFontFamilies: string[];
}

export interface PdfExportHistoryResponse {
  documentPdfExportHistory: PdfExportHistoryEntry[];
}
