// SPDX-License-Identifier: AGPL-3.0-or-later

import type { GraphQLError } from "graphql";

export function asJson(value: unknown): string {
  if (value === null || value === undefined) return "{}";
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return "{}";
  }
}

export function parseJsonField(value: string, fallback: unknown = {}) {
  const trimmed = value.trim();
  if (!trimmed) return fallback;
  return JSON.parse(trimmed);
}

export function fieldError(error: GraphQLError | undefined, field: string) {
  const extensions = error?.extensions as
    | { fieldErrors?: Record<string, string>; fields?: Record<string, string> }
    | undefined;
  return (
    extensions?.fieldErrors?.[field] ?? extensions?.fields?.[field] ?? null
  );
}

const SYSTEM_METADATA_FIELD_I18N_KEYS: Record<string, string> = {
  createdAt: "com.myoxus.document-metadata.field.created-at",
  updatedAt: "com.myoxus.document-metadata.field.updated-at",
  createdBy: "com.myoxus.document-metadata.field.created-by",
  updatedBy: "com.myoxus.document-metadata.field.updated-by",
  metadataRevision: "com.myoxus.document-metadata.field.metadata-revision",
  journalDate: "com.myoxus.document-metadata.field.journal-date",
  templateState: "com.myoxus.document-metadata.field.template-state",
};

const DOCUMENT_REQUIRED_MODE_I18N_KEYS: Record<string, string> = {
  never: "admin.documents.required-mode.never",
  always: "admin.documents.required-mode.always",
  by_status: "admin.documents.required-mode.by_status",
  by_type: "admin.documents.required-mode.by_type",
  by_status_and_type: "admin.documents.required-mode.by_status_and_type",
};

/**
 * Resolves the localized label for a document metadata field's `requiredMode`
 * enum while preserving unknown future server values cleanly.
 */
export function documentRequiredModeLabel(
  i18n: { t: (key: string) => string },
  mode: string,
): string {
  if (!Object.hasOwn(DOCUMENT_REQUIRED_MODE_I18N_KEYS, mode)) {
    return mode;
  }
  const i18nKey = DOCUMENT_REQUIRED_MODE_I18N_KEYS[mode]!;
  const translated = i18n.t(i18nKey);
  return translated === i18nKey ? mode : translated;
}

/**
 * Resolves a human-readable display label for built-in system metadata fields
 * whose persisted label still equals their raw camelCase key. Editor drafts
 * must keep the raw persisted `definition.label` to avoid accidental rewrites.
 */
export function metadataFieldDisplayLabel(
  i18n: { t: (key: string) => string },
  definition: { key: string; label: string },
): string {
  if (definition.label !== definition.key) {
    return definition.label;
  }
  if (!Object.hasOwn(SYSTEM_METADATA_FIELD_I18N_KEYS, definition.key)) {
    return definition.label;
  }
  const i18nKey = SYSTEM_METADATA_FIELD_I18N_KEYS[definition.key]!;
  const translated = i18n.t(i18nKey);
  return translated === i18nKey ? definition.label : translated;
}
