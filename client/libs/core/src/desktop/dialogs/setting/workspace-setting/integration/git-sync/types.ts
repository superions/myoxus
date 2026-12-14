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
  GitSyncAuthMethod,
  GitSyncConflictKind,
  GitSyncConflictResolution,
  GitSyncDirection,
  GitSyncFileDiagnosticKind,
  GitSyncOfficeSyncMode,
  GitSyncRunStatus,
  GitSyncSourceFormat,
  GitSyncStandaloneFileMode,
  GitSyncTriggerMode,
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

/**
 * Formats an ISO-8601 timestamp for the active UI locale, returning `"--"` when absent.
 */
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

/**
 * Formats a non-negative byte count as B / KB / MB, returning `"--"` for invalid values.
 */
export function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "--";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/**
 * Returns the localized label for a Git Sync direction enum value.
 */
export function syncDirectionLabel(
  t: ReturnType<typeof useI18n>,
  direction: GitSyncDirection,
): string {
  switch (direction) {
    case GitSyncDirection.Bidirectional:
      return t["com.myoxus.integration.git-sync.direction.bidirectional"]();
    case GitSyncDirection.MyoxusToGit:
      return t["com.myoxus.integration.git-sync.direction.push"]();
    case GitSyncDirection.GitToMyoxus:
      return t["com.myoxus.integration.git-sync.direction.pull"]();
  }
}

/**
 * Returns the localized label for a Git Sync trigger mode enum value.
 */
export function triggerModeLabel(
  t: ReturnType<typeof useI18n>,
  mode: GitSyncTriggerMode,
): string {
  switch (mode) {
    case GitSyncTriggerMode.Manual:
      return t["com.myoxus.integration.git-sync.trigger.manual"]();
    case GitSyncTriggerMode.Polling:
      return t["com.myoxus.integration.git-sync.trigger.polling"]();
    case GitSyncTriggerMode.Webhook:
      return t["com.myoxus.integration.git-sync.trigger.webhook"]();
    case GitSyncTriggerMode.Cron:
      return t["com.myoxus.integration.git-sync.trigger.cron"]();
    case GitSyncTriggerMode.HistoryCapture:
      return t["com.myoxus.integration.git-sync.trigger.history-capture"]();
  }
}

/**
 * Returns the localized label for a Git Sync authentication method enum value.
 */
export function authMethodLabel(
  t: ReturnType<typeof useI18n>,
  method: GitSyncAuthMethod,
): string {
  switch (method) {
    case GitSyncAuthMethod.HttpsToken:
      return t["com.myoxus.integration.git-sync.auth.token"]();
    case GitSyncAuthMethod.HttpsPassword:
      return t["com.myoxus.integration.git-sync.auth.https-password"]();
    case GitSyncAuthMethod.SshKey:
      return t["com.myoxus.integration.git-sync.auth.ssh-key"]();
  }
}

/**
 * Returns the localized label for a Git Sync run lifecycle status.
 */
export function runStatusLabel(
  t: ReturnType<typeof useI18n>,
  status: GitSyncRunStatus | string,
): string {
  switch (status) {
    case GitSyncRunStatus.Pending:
      return t["com.myoxus.integration.git-sync.run-status.pending"]();
    case GitSyncRunStatus.Running:
      return t["com.myoxus.integration.git-sync.run-status.running"]();
    case GitSyncRunStatus.Completed:
      return t["com.myoxus.integration.git-sync.run-status.completed"]();
    case GitSyncRunStatus.Failed:
      return t["com.myoxus.integration.git-sync.run-status.failed"]();
    case GitSyncRunStatus.Cancelled:
      return t["com.myoxus.integration.git-sync.run-status.cancelled"]();
    default:
      return status;
  }
}

/**
 * Returns the localized label for a document or file conflict kind.
 */
export function conflictTypeLabel(
  t: ReturnType<typeof useI18n>,
  conflictType: GitSyncConflictKind | string,
): string {
  switch (conflictType) {
    case GitSyncConflictKind.BothModified:
      return t["com.myoxus.integration.git-sync.conflict-type.both-modified"]();
    case GitSyncConflictKind.DeleteVsModify:
      return t[
        "com.myoxus.integration.git-sync.conflict-type.delete-vs-modify"
      ]();
    case GitSyncConflictKind.ModifyVsDelete:
      return t[
        "com.myoxus.integration.git-sync.conflict-type.modify-vs-delete"
      ]();
    case GitSyncConflictKind.RenameVsRename:
      return t[
        "com.myoxus.integration.git-sync.conflict-type.rename-vs-rename"
      ]();
    case GitSyncConflictKind.RenameVsModify:
      return t[
        "com.myoxus.integration.git-sync.conflict-type.rename-vs-modify"
      ]();
    default:
      return conflictType;
  }
}

/**
 * Returns the localized label for an Office file handling mode.
 */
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

/**
 * Returns the localized label for a standalone non-Markdown file handling mode.
 */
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

/**
 * Returns the localized badge label for a synchronized document source format.
 */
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

/**
 * Returns the localized label for a per-file sync diagnostic kind.
 */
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

/**
 * Maps a per-file diagnostic kind to its semantic notice/badge tone.
 */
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

/**
 * Returns the localized button label for a server-allowed conflict resolution action.
 */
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
