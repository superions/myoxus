// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  GitSyncAuthMethod,
  GitSyncCronMisfirePolicy,
  GitSyncDirection,
  GitSyncFileDiagnosticKind,
  GitSyncOfficeSyncMode,
  GitSyncRunSource,
  GitSyncSourceFormat,
  GitSyncStandaloneFileMode,
  GitSyncTriggerMode,
} from "@myoxus/graphql";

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

export function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "--";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function isGitSyncTriggerMode(
  value: string,
): value is GitSyncTriggerMode {
  return Object.values(GitSyncTriggerMode).some(
    (candidate) => candidate === value,
  );
}
