// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type GetGitSyncBindingsQuery,
  type GetGitSyncConflictsQuery,
  type GetGitSyncFileBindingsQuery,
  type GetGitSyncFileConflictsQuery,
  type GetGitSyncPoliciesQuery,
  type GetGitSyncProfileQuery,
  type GetGitSyncRunsQuery,
  type GetGitSyncStatusQuery,
  GitSyncConflictResolution,
  GitSyncFileDiagnosticKind,
  GitSyncOfficeSyncMode,
  GitSyncSourceFormat,
  GitSyncStandaloneFileMode,
} from "@myoxus/graphql";
import type { useI18n } from "@myoxus/i18n";

export type GitSyncPolicies =
  GetGitSyncPoliciesQuery["serverConfig"]["gitSync"];
export type GitSyncProfile = NonNullable<
  NonNullable<GetGitSyncProfileQuery["workspace"]>["gitSyncProfile"]
>;
export type GitSyncStatus = NonNullable<
  NonNullable<GetGitSyncStatusQuery["workspace"]>["gitSyncStatus"]
>;
export type GitSyncRun = NonNullable<
  GetGitSyncRunsQuery["workspace"]
>["gitSyncRuns"][number];
export type GitSyncFileDiagnostic = GitSyncRun["fileDiagnostics"][number];
export type GitSyncConflict = NonNullable<
  GetGitSyncConflictsQuery["workspace"]
>["gitSyncConflicts"][number];
export type GitSyncFileConflict = NonNullable<
  GetGitSyncFileConflictsQuery["workspace"]
>["gitSyncFileConflicts"][number];
export type GitSyncBinding = NonNullable<
  GetGitSyncBindingsQuery["workspace"]
>["gitSyncBindings"][number];
export type GitSyncFileBinding = NonNullable<
  GetGitSyncFileBindingsQuery["workspace"]
>["gitSyncFileBindings"][number];

export const INHERIT_MODE_VALUE = "inherit";

export const OFFICE_SYNC_MODES: readonly GitSyncOfficeSyncMode[] = [
  GitSyncOfficeSyncMode.ConvertDocumentsOnly,
  GitSyncOfficeSyncMode.ConvertAll,
  GitSyncOfficeSyncMode.AttachmentPage,
];

export const STANDALONE_FILE_MODES: readonly GitSyncStandaloneFileMode[] = [
  GitSyncStandaloneFileMode.AttachmentPages,
  GitSyncStandaloneFileMode.DocumentsOnly,
  GitSyncStandaloneFileMode.RawFiles,
];

export function formatDate(
  language: string | undefined,
  iso: string | null | undefined,
): string {
  if (!iso) return "--";
  try {
    return new Intl.DateTimeFormat(language, {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(new Date(iso));
  } catch {
    return iso;
  }
}

export function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "--";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function officeSyncModeLabel(
  t: ReturnType<typeof useI18n>,
  mode: GitSyncOfficeSyncMode,
): string {
  switch (mode) {
    case GitSyncOfficeSyncMode.ConvertDocumentsOnly:
      return t[
        "com.myoxus.integration.git-sync.office-mode.convert-documents-only"
      ]();
    case GitSyncOfficeSyncMode.ConvertAll:
      return t["com.myoxus.integration.git-sync.office-mode.convert-all"]();
    case GitSyncOfficeSyncMode.AttachmentPage:
      return t["com.myoxus.integration.git-sync.office-mode.attachment-page"]();
  }
}

export function standaloneFileModeLabel(
  t: ReturnType<typeof useI18n>,
  mode: GitSyncStandaloneFileMode,
): string {
  switch (mode) {
    case GitSyncStandaloneFileMode.AttachmentPages:
      return t[
        "com.myoxus.integration.git-sync.standalone-mode.attachment-pages"
      ]();
    case GitSyncStandaloneFileMode.DocumentsOnly:
      return t[
        "com.myoxus.integration.git-sync.standalone-mode.documents-only"
      ]();
    case GitSyncStandaloneFileMode.RawFiles:
      return t["com.myoxus.integration.git-sync.standalone-mode.raw-files"]();
  }
}

export function sourceFormatLabel(
  t: ReturnType<typeof useI18n>,
  format: GitSyncSourceFormat,
): string {
  switch (format) {
    case GitSyncSourceFormat.Markdown:
      return t["com.myoxus.integration.git-sync.source-format.markdown"]();
    case GitSyncSourceFormat.Docx:
      return t["com.myoxus.integration.git-sync.source-format.docx"]();
    case GitSyncSourceFormat.Odt:
      return t["com.myoxus.integration.git-sync.source-format.odt"]();
    case GitSyncSourceFormat.Pptx:
      return t["com.myoxus.integration.git-sync.source-format.pptx"]();
    case GitSyncSourceFormat.BinaryDocument:
      return t[
        "com.myoxus.integration.git-sync.source-format.binary-document"
      ]();
  }
}

export function diagnosticKindLabel(
  t: ReturnType<typeof useI18n>,
  kind: GitSyncFileDiagnosticKind,
): string {
  switch (kind) {
    case GitSyncFileDiagnosticKind.MimeDenied:
      return t["com.myoxus.integration.git-sync.diagnostic.mime-denied"]();
    case GitSyncFileDiagnosticKind.MimeWarned:
      return t["com.myoxus.integration.git-sync.diagnostic.mime-warned"]();
    case GitSyncFileDiagnosticKind.PasswordProtected:
      return t[
        "com.myoxus.integration.git-sync.diagnostic.password-protected"
      ]();
    case GitSyncFileDiagnosticKind.ConversionFailed:
      return t[
        "com.myoxus.integration.git-sync.diagnostic.conversion-failed"
      ]();
    case GitSyncFileDiagnosticKind.SizeLimitExceeded:
      return t[
        "com.myoxus.integration.git-sync.diagnostic.size-limit-exceeded"
      ]();
    case GitSyncFileDiagnosticKind.AmbiguousFolder:
      return t["com.myoxus.integration.git-sync.diagnostic.ambiguous-folder"]();
  }
}

export function diagnosticTone(
  kind: GitSyncFileDiagnosticKind,
): "error" | "warning" {
  switch (kind) {
    case GitSyncFileDiagnosticKind.MimeDenied:
    case GitSyncFileDiagnosticKind.ConversionFailed:
    case GitSyncFileDiagnosticKind.SizeLimitExceeded:
      return "error";
    case GitSyncFileDiagnosticKind.MimeWarned:
    case GitSyncFileDiagnosticKind.PasswordProtected:
    case GitSyncFileDiagnosticKind.AmbiguousFolder:
      return "warning";
  }
}

export function resolutionLabel(
  t: ReturnType<typeof useI18n>,
  resolution: GitSyncConflictResolution,
): string {
  switch (resolution) {
    case GitSyncConflictResolution.MyoxusWins:
      return t["com.myoxus.integration.git-sync.resolve.keep-myoxus"]();
    case GitSyncConflictResolution.GitWins:
      return t["com.myoxus.integration.git-sync.resolve.keep-git"]();
    case GitSyncConflictResolution.ManualMerge:
      return t[
        "com.myoxus.integration.git-sync.conflict.resolve.manual-merge"
      ]();
    case GitSyncConflictResolution.Dismissed:
      return t["com.myoxus.common.dismiss"]();
  }
}
