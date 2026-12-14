import type { DocProps } from "@myoxus/core/editor/initialization";
import type { DocMode } from "@virgultum/editor/model";

/**
 * Persisted document primary mode stored in `document_presentation_state.primary_mode`
 * (and local `DocPropertiesStore.primaryMode`).
 *
 * `"presentation"` opens inside Virgultum's `"edgeless"` canvas surface while
 * retaining canonical presentation identity across navigation, filters, tabs,
 * and export pipelines.
 */
export type DocumentPrimaryMode = DocMode | "presentation";

export function normalizeDocumentPrimaryMode(
  mode: string | null | undefined,
): DocumentPrimaryMode {
  if (mode === "presentation" || mode === "edgeless") return mode;
  return "page";
}

export function primaryModeToEditorMode(
  mode: string | null | undefined,
): DocMode {
  return mode === "edgeless" || mode === "presentation" ? "edgeless" : "page";
}

export interface DocCreateOptions {
  id?: string;
  title?: string;
  primaryMode?: DocumentPrimaryMode;
  skipInit?: boolean;
  docProps?: DocProps;
  isTemplate?: boolean;
}
