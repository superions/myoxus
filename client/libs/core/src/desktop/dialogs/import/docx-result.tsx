// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Button,
  Group,
  MyoxusLoader,
  MyoxusText,
  Notice,
  PasswordInput,
  Stack,
  Text,
  notify,
} from "@myoxus/ui-facade";
import { openFilesWith } from "@virgultum/editor/shared/utils";
import { useCallback, useEffect, useState } from "react";

import { useNavigateHelper } from "../../../components/hooks/use-navigate-helper";
import { officeFileFormatBadge } from "../../../editor/virgultum/doc-editor/office-block-insert";
import {
  expandFolderBranchInSidebar,
  linkDocIdsIntoFolder,
} from "../../../modules/organize/folder-file-drop";
import { OrganizeService } from "../../../modules/organize/services/organize";
import { StructureTreeStateService } from "../../../modules/structure-tree";
import { WorkbenchService } from "../../../modules/workbench/services/workbench";
import {
  DocsService,
  type DocxImportAttempt,
  type DocxImportErrorReason,
  type OfficeImportMode,
} from "../../../modules/doc/services/docs";
import { ConversionDiagnostics } from "../../../modules/file-export/conversion-diagnostics";

const errorKeys = {
  format: "com.myoxus.import.text-doc.format",
  empty: "com.myoxus.import.text-doc.empty",
  size: "com.myoxus.import.text-doc.size",
  policy: "com.myoxus.import.text-doc.policy",
  permission: "com.myoxus.import.text-doc.permission",
  unavailable: "com.myoxus.import.text-doc.unavailable",
  conversion: "com.myoxus.import.text-doc.conversion",
  password_required: "com.myoxus.import.text-doc.password-required",
  invalid_password: "com.myoxus.import.text-doc.invalid-password",
  unknown: "com.myoxus.import.text-doc.unknown",
} as const satisfies Record<DocxImportErrorReason, string>;

export function DocxImportStatus({
  attempt,
  onOpen,
  onInspect,
  onSelect,
  onUnlock,
}: {
  attempt: DocxImportAttempt;
  onOpen: () => void;
  onInspect: () => void;
  onSelect?: () => void;
  onUnlock?: (password: string) => void | Promise<void>;
}) {
  const t = useI18n();
  const [password, setPassword] = useState("");
  useEffect(() => {
    setPassword("");
    return () => {
      setPassword("");
    };
  }, [attempt.attemptId]);

  const pending =
    attempt.status === "selecting" || attempt.status === "importing";
  const formatBadge = officeFileFormatBadge(attempt.filename);
  const needsPassword =
    attempt.status === "error" &&
    (attempt.reason === "password_required" ||
      attempt.reason === "invalid_password");
  const canInlineUnlock = Boolean(
    needsPassword &&
    attempt.status === "error" &&
    attempt.canRetryWithPassword &&
    onUnlock,
  );

  const submitPassword = (value: string) => {
    if (!onUnlock || !value) return;
    setPassword("");
    void onUnlock(value);
  };

  return (
    <Stack data-testid="docx-import-result" role="status" aria-live="polite">
      <Group justify="space-between" wrap="nowrap">
        <Text title={attempt.filename}>
          {attempt.status === "complete"
            ? attempt.title
            : (attempt.filename ??
              (attempt.mode === "page"
                ? t["com.myoxus.import.office-as-page"]()
                : t["com.myoxus.import.office"]()))}
        </Text>
        {formatBadge ? <Badge>{formatBadge}</Badge> : null}
      </Group>
      <MyoxusText tone="secondary">{attempt.workspaceName}</MyoxusText>
      {pending ? (
        <>
          <Group>
            <MyoxusLoader />
            <Text>{t["com.myoxus.import.status.importing.title"]()}</Text>
          </Group>
          <Text>
            {attempt.status === "selecting"
              ? attempt.mode === "page"
                ? t["com.myoxus.import.text-doc.page-selecting"]()
                : t["com.myoxus.import.text-doc.selecting"]()
              : t["com.myoxus.import.text-doc.pending"]()}
          </Text>
        </>
      ) : attempt.status === "complete" ? (
        <>
          <Notice
            tone={attempt.warnings.length ? "warning" : "success"}
            title={
              attempt.warnings.length
                ? t["com.myoxus.conversion.limited"]()
                : t["com.myoxus.import.status.success.title"]()
            }
          >
            {attempt.mode === "page" || attempt.warnings.length > 0 ? (
              <ConversionDiagnostics warnings={attempt.warnings} bestEffort />
            ) : (
              <MyoxusText>
                {t["com.myoxus.import.text-doc.complete"]()}
              </MyoxusText>
            )}
          </Notice>
          {!attempt.ready && !attempt.detached && (
            <Text>{t["com.myoxus.import.text-doc.sync"]()}</Text>
          )}
          <Button
            variant="primary"
            onClick={attempt.ready || attempt.detached ? onOpen : onInspect}
          >
            {attempt.ready || attempt.detached
              ? t["com.myoxus.database.document_link.open"]()
              : t["All content"]()}
          </Button>
        </>
      ) : attempt.status === "error" ? (
        <>
          <Notice
            tone={
              attempt.reason === "unknown" ||
              attempt.reason === "password_required"
                ? "warning"
                : "error"
            }
            title={
              attempt.reason === "unknown"
                ? t["com.myoxus.import.text-doc.unknown-title"]()
                : needsPassword
                  ? t["com.myoxus.office.password.title"]()
                  : t["com.myoxus.import.status.failed.title"]()
            }
          >
            {attempt.reason === "format" && attempt.mode === "page"
              ? t["com.myoxus.import.text-doc.page-format"]()
              : t[errorKeys[attempt.reason]]()}
          </Notice>
          {canInlineUnlock ? (
            <Stack data-testid="office-import-password-form">
              <PasswordInput
                value={password}
                onChange={setPassword}
                onEnter={submitPassword}
                placeholder={t["com.myoxus.office.password.placeholder"]()}
                aria-label={t["com.myoxus.office.password.placeholder"]()}
                status={
                  attempt.reason === "invalid_password" ? "error" : "default"
                }
                autoComplete="off"
                data-testid="office-import-password-input"
              />
              {onSelect ? (
                <Group>
                  <Button
                    variant="primary"
                    disabled={!password}
                    data-testid="office-import-password-submit"
                    onClick={() => submitPassword(password)}
                  >
                    {t["com.myoxus.office.password.unlock"]()}
                  </Button>
                  <Button onClick={onSelect}>
                    {t["com.myoxus.workspace-import.choose-file"]()}
                  </Button>
                </Group>
              ) : (
                <Button
                  variant="primary"
                  disabled={!password}
                  data-testid="office-import-password-submit"
                  onClick={() => submitPassword(password)}
                >
                  {t["com.myoxus.office.password.unlock"]()}
                </Button>
              )}
            </Stack>
          ) : attempt.reason === "unknown" || !onSelect ? (
            <Button variant="primary" onClick={onInspect}>
              {t["All content"]()}
            </Button>
          ) : (
            <Button variant="primary" onClick={onSelect}>
              {t["com.myoxus.workspace-import.choose-file"]()}
            </Button>
          )}
        </>
      ) : null}
    </Stack>
  );
}

function ImportNotification({
  docs,
  navigate,
  id,
  attemptId,
}: {
  docs: DocsService;
  navigate: (workspace: string, document: string) => void;
  id: string;
  attemptId: string;
}) {
  const attempt = useLiveData(docs.docxImport$);
  useEffect(() => {
    if (!attempt || attempt.attemptId !== attemptId) notify.dismiss(id);
  }, [attempt, attemptId, id]);
  if (!attempt || attempt.attemptId !== attemptId) return null;
  return (
    <DocxImportStatus
      attempt={attempt}
      onOpen={() => {
        if (attempt.status === "complete") {
          navigate(attempt.workspaceId, attempt.id);
        }
      }}
      onInspect={() => navigate(attempt.workspaceId, "all")}
      onUnlock={async (password) => {
        const next = docs.retryOfficeImportWithPassword(
          attempt.attemptId,
          password,
        );
        showDocxImportNotification(docs, navigate);
        await next;
      }}
    />
  );
}

const notifications = new WeakMap<DocsService, string>();

export function showDocxImportNotification(
  docs: DocsService,
  navigate: (workspace: string, document: string) => void,
) {
  const attempt = docs.docxImport$.value;
  if (!attempt) return;
  const id = `docx-import-${attempt.attemptId}`;
  const previous = notifications.get(docs);
  notifications.set(docs, id);
  if (previous && previous !== id) notify.dismiss(previous);
  notify(
    {
      message: (
        <ImportNotification
          docs={docs}
          id={id}
          attemptId={attempt.attemptId}
          navigate={navigate}
        />
      ),
      onDismiss: () => {
        if (notifications.get(docs) === id) notifications.delete(docs);
        docs.dismissDocxImportResult(attempt.attemptId);
      },
    },
    { id, duration: 0 },
  );
}

export function useOwnedDocxImport({
  onComplete,
  presentation,
  targetFolderId,
}: {
  onComplete?: (result: {
    docIds: string[];
    docx: Extract<DocxImportAttempt, { status: "complete" }>;
  }) => void;
  presentation: "dialog" | "notification";
  targetFolderId?: string;
}) {
  const docs = useService(DocsService);
  const { jumpToPage } = useNavigateHelper();
  const workbench = useService(WorkbenchService).workbench;
  const organizeService = useServiceOptional(OrganizeService);
  const structureTreeStateService = useServiceOptional(
    StructureTreeStateService,
  );
  return useCallback(
    async (droppedFile?: File, mode: OfficeImportMode = "text_doc") => {
      const state = docs.docxImport$.value;
      if (
        state?.status === "selecting" ||
        state?.status === "importing" ||
        (state?.status === "error" && state.reason === "unknown")
      ) {
        if (presentation === "notification")
          showDocxImportNotification(docs, jumpToPage);
        return;
      }
      const originView = workbench.activeView$.value;
      const originPath = workbench.location$.value.pathname;
      const acceptType = mode === "page" ? "OfficePage" : "Office";
      const notifyFolderImported = (docId: string) => {
        if (!targetFolderId || !organizeService) return;
        if (mode === "page") {
          linkDocIdsIntoFolder(
            organizeService,
            structureTreeStateService,
            targetFolderId,
            [docId],
          );
          return;
        }
        expandFolderBranchInSidebar(
          organizeService,
          structureTreeStateService,
          targetFolderId,
        );
        organizeService.markRecentlyImportedDocs([docId]);
        organizeService.notifyFolderImportCompleted();
      };
      const request = docs.importDocx(
        droppedFile
          ? async () => droppedFile
          : async () => (await openFilesWith(acceptType, false))?.[0],
        originPath,
        {
          mode,
          ...(targetFolderId
            ? {
                ...(mode === "text_doc" ? { folderId: targetFolderId } : {}),
                onPasswordRetryComplete: notifyFolderImported,
              }
            : {}),
        },
      );
      if (presentation === "notification")
        showDocxImportNotification(docs, jumpToPage);
      const result = await request;
      if (result?.status === "complete" && !result.detached && targetFolderId) {
        notifyFolderImported(result.id);
      }
      // An old menu closure must not navigate the user away from a later document
      // or reinterpret completion in a different workspace. Its notice retains Open.
      if (
        presentation === "notification" &&
        result?.status === "complete" &&
        result.ready &&
        !result.detached &&
        workbench.activeView$.value === originView &&
        workbench.location$.value.pathname === result.origin
      ) {
        onComplete?.({ docIds: [result.id], docx: result });
      }
    },
    [
      docs,
      jumpToPage,
      onComplete,
      organizeService,
      presentation,
      structureTreeStateService,
      targetFolderId,
      workbench,
    ],
  );
}
