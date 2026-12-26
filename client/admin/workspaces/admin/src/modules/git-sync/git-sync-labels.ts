// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  GitSyncAuthMethod,
  GitSyncConflictKind,
  GitSyncCronMisfirePolicy,
  GitSyncDirection,
  GitSyncFileDiagnosticKind,
  GitSyncOfficeSyncMode,
  GitSyncRunSource,
  GitSyncRunStatus,
  GitSyncSourceFormat,
  GitSyncStandaloneFileMode,
  GitSyncTriggerMode,
} from "@myoxus/graphql";
import type { useI18n } from "@myoxus/i18n";

import { formatAdminBytes } from "../../utils/locale-format";

/** Sentinel select option representing server-default inheritance. */
export const INHERIT_MODE_VALUE = "inherit";

export const GIT_SYNC_TRIGGER_LABELS = {
  [GitSyncTriggerMode.Manual]: "com.myoxus.integration.git-sync.trigger.manual",
  [GitSyncTriggerMode.Polling]:
    "com.myoxus.integration.git-sync.trigger.polling",
  [GitSyncTriggerMode.Webhook]:
    "com.myoxus.integration.git-sync.trigger.webhook",
  [GitSyncTriggerMode.Cron]: "com.myoxus.integration.git-sync.trigger.cron",
  [GitSyncTriggerMode.HistoryCapture]:
    "com.myoxus.integration.git-sync.trigger.history-capture",
} as const;

export const GIT_SYNC_RUN_SOURCE_LABELS = {
  [GitSyncRunSource.Manual]: "com.myoxus.integration.git-sync.trigger.manual",
  [GitSyncRunSource.Polling]: "com.myoxus.integration.git-sync.trigger.polling",
  [GitSyncRunSource.Webhook]: "com.myoxus.integration.git-sync.trigger.webhook",
  [GitSyncRunSource.Cron]: "com.myoxus.integration.git-sync.trigger.cron",
  [GitSyncRunSource.HistoryCapture]:
    "com.myoxus.integration.git-sync.trigger.history-capture",
} as const;

export const GIT_SYNC_DIRECTION_LABELS = {
  [GitSyncDirection.Bidirectional]:
    "com.myoxus.integration.git-sync.direction.bidirectional",
  [GitSyncDirection.MyoxusToGit]:
    "com.myoxus.integration.git-sync.direction.push",
  [GitSyncDirection.GitToMyoxus]:
    "com.myoxus.integration.git-sync.direction.pull",
} as const;

export const GIT_SYNC_AUTH_LABELS = {
  [GitSyncAuthMethod.HttpsToken]: "com.myoxus.integration.git-sync.auth.token",
  [GitSyncAuthMethod.HttpsPassword]:
    "com.myoxus.integration.git-sync.auth.https-password",
  [GitSyncAuthMethod.SshKey]: "com.myoxus.integration.git-sync.auth.ssh-key",
} as const;

export const GIT_SYNC_MISFIRE_LABELS = {
  [GitSyncCronMisfirePolicy.Skip]:
    "com.myoxus.integration.git-sync.misfire.skip",
  [GitSyncCronMisfirePolicy.RunOnce]:
    "com.myoxus.integration.git-sync.misfire.run-once",
} as const;

export const GIT_SYNC_OFFICE_MODE_LABELS = {
  [GitSyncOfficeSyncMode.ConvertDocumentsOnly]:
    "com.myoxus.integration.git-sync.office-mode.convert-documents-only",
  [GitSyncOfficeSyncMode.ConvertAll]:
    "com.myoxus.integration.git-sync.office-mode.convert-all",
  [GitSyncOfficeSyncMode.AttachmentPage]:
    "com.myoxus.integration.git-sync.office-mode.attachment-page",
} as const;

export const GIT_SYNC_STANDALONE_FILE_MODE_LABELS = {
  [GitSyncStandaloneFileMode.AttachmentPages]:
    "com.myoxus.integration.git-sync.standalone-mode.attachment-pages",
  [GitSyncStandaloneFileMode.DocumentsOnly]:
    "com.myoxus.integration.git-sync.standalone-mode.documents-only",
  [GitSyncStandaloneFileMode.RawFiles]:
    "com.myoxus.integration.git-sync.standalone-mode.raw-files",
} as const;

export const GIT_SYNC_SOURCE_FORMAT_LABELS = {
  [GitSyncSourceFormat.Markdown]:
    "com.myoxus.integration.git-sync.source-format.markdown",
  [GitSyncSourceFormat.Docx]:
    "com.myoxus.integration.git-sync.source-format.docx",
  [GitSyncSourceFormat.Odt]:
    "com.myoxus.integration.git-sync.source-format.odt",
  [GitSyncSourceFormat.Pptx]:
    "com.myoxus.integration.git-sync.source-format.pptx",
  [GitSyncSourceFormat.BinaryDocument]:
    "com.myoxus.integration.git-sync.source-format.binary-document",
} as const;

export const GIT_SYNC_DIAGNOSTIC_KIND_LABELS = {
  [GitSyncFileDiagnosticKind.MimeDenied]:
    "com.myoxus.integration.git-sync.diagnostic.mime-denied",
  [GitSyncFileDiagnosticKind.MimeWarned]:
    "com.myoxus.integration.git-sync.diagnostic.mime-warned",
  [GitSyncFileDiagnosticKind.PasswordProtected]:
    "com.myoxus.integration.git-sync.diagnostic.password-protected",
  [GitSyncFileDiagnosticKind.ConversionFailed]:
    "com.myoxus.integration.git-sync.diagnostic.conversion-failed",
  [GitSyncFileDiagnosticKind.SizeLimitExceeded]:
    "com.myoxus.integration.git-sync.diagnostic.size-limit-exceeded",
  [GitSyncFileDiagnosticKind.AmbiguousFolder]:
    "com.myoxus.integration.git-sync.diagnostic.ambiguous-folder",
} as const;

/**
 * Maps a per-file diagnostic kind to its semantic badge/notice tone.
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
 * Formats a non-negative byte size into locale-aware B / KB / MB / GB / TB text.
 */
export function formatFileSize(bytes: number, language?: string): string {
  return formatAdminBytes(language, bytes, {
    fallback: "--",
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  });
}

/**
 * Type guard checking whether a raw string matches a known `GitSyncTriggerMode`.
 */
export function isGitSyncTriggerMode(
  value: string,
): value is GitSyncTriggerMode {
  return Object.values(GitSyncTriggerMode).some(
    (candidate) => candidate === value,
  );
}

/**
 * Fallback humanizer used only for unrecognized enum/server tokens.
 */
function formatFallbackLabel(value: string): string {
  return value
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/_/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase());
}

/**
 * Returns the localized label for a Git Sync run lifecycle status.
 */
export function runStatusLabel(
  i18n: ReturnType<typeof useI18n>,
  status: GitSyncRunStatus | string,
): string {
  switch (status.toLowerCase()) {
    case "pending":
      return i18n.t("com.myoxus.integration.git-sync.run-status.pending");
    case "running":
    case "in_progress":
      return i18n.t("com.myoxus.integration.git-sync.run-status.running");
    case "completed":
    case "success":
    case "ok":
      return i18n.t("com.myoxus.integration.git-sync.run-status.completed");
    case "failed":
    case "error":
      return i18n.t("com.myoxus.integration.git-sync.run-status.failed");
    case "cancelled":
      return i18n.t("com.myoxus.integration.git-sync.run-status.cancelled");
    default:
      return formatFallbackLabel(status);
  }
}

/**
 * Returns the localized label for a document or file conflict kind.
 */
export function conflictTypeLabel(
  i18n: ReturnType<typeof useI18n>,
  conflictType: GitSyncConflictKind | string,
): string {
  switch (conflictType) {
    case GitSyncConflictKind.BothModified:
    case "both_modified":
      return i18n.t(
        "com.myoxus.integration.git-sync.conflict-type.both-modified",
      );
    case GitSyncConflictKind.DeleteVsModify:
    case "delete_vs_modify":
      return i18n.t(
        "com.myoxus.integration.git-sync.conflict-type.delete-vs-modify",
      );
    case GitSyncConflictKind.ModifyVsDelete:
    case "modify_vs_delete":
      return i18n.t(
        "com.myoxus.integration.git-sync.conflict-type.modify-vs-delete",
      );
    case GitSyncConflictKind.RenameVsRename:
    case "rename_vs_rename":
      return i18n.t(
        "com.myoxus.integration.git-sync.conflict-type.rename-vs-rename",
      );
    case GitSyncConflictKind.RenameVsModify:
    case "rename_vs_modify":
      return i18n.t(
        "com.myoxus.integration.git-sync.conflict-type.rename-vs-modify",
      );
    default:
      return formatFallbackLabel(conflictType);
  }
}

/**
 * Returns the localized label for a partial sync session lifecycle status.
 */
export function partialStatusLabel(
  i18n: ReturnType<typeof useI18n>,
  status: string,
): string {
  switch (status.toLowerCase()) {
    case "open":
      return i18n.t("admin.git-sync.activity.partial-status.open");
    case "completed":
      return i18n.t("admin.git-sync.activity.partial-status.completed");
    case "completedwithfailures":
    case "completed_with_failures":
      return i18n.t(
        "admin.git-sync.activity.partial-status.completed-with-failures",
      );
    case "cancelled":
      return i18n.t("admin.git-sync.activity.partial-status.cancelled");
    default:
      return formatFallbackLabel(status);
  }
}

/**
 * Returns the localized label for a failed run error classification token.
 */
export function errorClassLabel(
  i18n: ReturnType<typeof useI18n>,
  errorClass: string,
): string {
  switch (errorClass.toLowerCase()) {
    case "gitauth":
    case "git_auth":
      return i18n.t("admin.git-sync.activity.error-class.git-auth");
    case "gitnetwork":
    case "git_network":
      return i18n.t("admin.git-sync.activity.error-class.git-network");
    case "gitconflict":
    case "git_conflict":
      return i18n.t("admin.git-sync.activity.error-class.git-conflict");
    case "importerror":
    case "import_error":
      return i18n.t("admin.git-sync.activity.error-class.import-error");
    case "exporterror":
    case "export_error":
      return i18n.t("admin.git-sync.activity.error-class.export-error");
    case "internalerror":
    case "internal_error":
      return i18n.t("admin.git-sync.activity.error-class.internal-error");
    default:
      return formatFallbackLabel(errorClass);
  }
}

/**
 * Returns the localized label for a trigger mode string, falling back cleanly
 * when an unrecognized value is returned by an older or newer server.
 */
export function triggerModeLabel(
  i18n: ReturnType<typeof useI18n>,
  mode: string,
): string {
  if (isGitSyncTriggerMode(mode)) {
    return i18n.t(GIT_SYNC_TRIGGER_LABELS[mode]);
  }
  return formatFallbackLabel(mode);
}
