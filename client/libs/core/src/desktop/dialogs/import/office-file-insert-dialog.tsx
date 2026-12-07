// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import {
  type DialogComponentProps,
  type WORKSPACE_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs";
import {
  DocsService,
  type DocxImportErrorReason,
} from "@myoxus/core/modules/doc/services/docs";
import { ConversionDiagnostics } from "@myoxus/core/modules/file-export/conversion-diagnostics";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import { useI18n } from "@myoxus/i18n";
import { useService } from "@myoxus/infra";
import {
  Badge,
  Button,
  DialogFooterActions,
  Group,
  Modal,
  MyoxusLoader,
  MyoxusText,
  Notice,
  PasswordInput,
  SelectableCardRow,
  Stack,
  Title,
  notify,
} from "@myoxus/ui-facade";
import { useEffect, useRef, useState } from "react";

import { officeFileFormatBadge } from "../../../editor/virgultum/doc-editor/office-block-insert";
import { showDocxImportNotification } from "./docx-result";

type InsertChoice = "insert" | "subpage" | "attachment";

const subpageErrorKeys = {
  format: "com.myoxus.import.word.format",
  empty: "com.myoxus.import.word.empty",
  size: "com.myoxus.import.word.size",
  permission: "com.myoxus.import.word.permission",
  unavailable: "com.myoxus.import.word.unavailable",
  conversion: "com.myoxus.import.word.conversion",
  password_required: "com.myoxus.import.word.password-required",
  invalid_password: "com.myoxus.import.word.invalid-password",
  unknown: "com.myoxus.import.word.unknown",
} as const satisfies Record<DocxImportErrorReason, string>;

const insertErrorKeys = {
  ...subpageErrorKeys,
  permission: "com.myoxus.no-permission",
  unknown: "com.myoxus.import.status.failed.message",
} as const satisfies Record<DocxImportErrorReason, string>;

/**
 * Workspace-lifecycle dialog shown when a single Office file is dropped or
 * pasted onto a writable online cloud Page. Offers direct editable block
 * insertion, linked sub-page creation, or keeping the original file attachment.
 */
export function OfficeFileInsertDialog({
  file,
  targetDocId,
  onInsertBlocks,
  onInsertLinkedSubPage,
  onKeepAttachment,
  close,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["office-file-insert"]>) {
  const t = useI18n();
  const docs = useService(DocsService);
  const workbench = useService(WorkbenchService).workbench;
  const { jumpToPage } = useNavigateHelper();
  const [selected, setSelected] = useState<InsertChoice>("insert");
  const [busy, setBusy] = useState(false);
  const [password, setPassword] = useState("");
  const [errorReason, setErrorReason] = useState<DocxImportErrorReason | null>(
    null,
  );
  const busyRef = useRef(false);
  const mountedRef = useRef(true);
  const abortRef = useRef<AbortController | null>(null);
  const formatBadge = officeFileFormatBadge(file.name, file.type);
  const needsPassword =
    errorReason === "password_required" || errorReason === "invalid_password";

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
      abortRef.current = null;
      setPassword("");
    };
  }, []);

  const finishBusy = () => {
    busyRef.current = false;
    if (mountedRef.current) setBusy(false);
  };

  const runChoice = async (
    choice: InsertChoice,
    submittedPassword?: string,
  ) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setSelected(choice);
    setErrorReason(null);
    setPassword("");
    setBusy(true);
    try {
      if (choice === "insert") {
        abortRef.current?.abort();
        const controller = new AbortController();
        abortRef.current = controller;
        const res = await docs.importOfficeBlocks({
          file,
          targetDocId,
          signal: controller.signal,
          ...(submittedPassword !== undefined
            ? { password: submittedPassword }
            : {}),
        });
        if (!mountedRef.current || controller.signal.aborted) {
          finishBusy();
          return;
        }
        if (!res.ok) {
          setErrorReason(res.reason);
          finishBusy();
          return;
        }
        onInsertBlocks(res.payload);
        if (res.payload.warnings.length > 0) {
          notify(
            {
              title: t["com.myoxus.conversion.limited"](),
              message: (
                <ConversionDiagnostics
                  warnings={res.payload.warnings}
                  bestEffort
                />
              ),
            },
            { duration: 0 },
          );
        }
        busyRef.current = false;
        close();
        return;
      }
      if (choice === "subpage") {
        // Refuse to share an already-running or unknown-outcome DocsService
        // import attempt so we never link an unrelated document into this page.
        const existingAttempt = docs.docxImport$?.value ?? null;
        if (
          existingAttempt?.status === "selecting" ||
          existingAttempt?.status === "importing"
        ) {
          setErrorReason("unavailable");
          finishBusy();
          return;
        }
        if (
          existingAttempt?.status === "error" &&
          existingAttempt.reason === "unknown"
        ) {
          setErrorReason("unknown");
          finishBusy();
          return;
        }
        const priorAttemptId = existingAttempt?.attemptId;
        const originPath = workbench.location$.value.pathname;
        const result = await docs.importDocx(
          async () => file,
          originPath,
          submittedPassword !== undefined
            ? { password: submittedPassword }
            : undefined,
        );
        if (!result || result.attemptId === priorAttemptId) {
          finishBusy();
          return;
        }
        if (!mountedRef.current) {
          // Dialog unmounted while sub-page creation was in flight; hand the
          // settled DocsService attempt to the shared toast host so neither
          // created pages nor unknown/password outcomes are silently orphaned.
          if (result.status === "complete" || result.status === "error") {
            showDocxImportNotification(docs, jumpToPage);
          }
          finishBusy();
          return;
        }
        if (result.status === "error") {
          setErrorReason(result.reason);
          if (
            result.reason === "password_required" ||
            result.reason === "invalid_password"
          ) {
            // Keep password recovery inline inside this modal instead of
            // duplicating it in a toast notification.
            docs.dismissDocxImportResult(result.attemptId);
          } else {
            showDocxImportNotification(docs, jumpToPage);
          }
          finishBusy();
          return;
        }
        if (result.status === "complete") {
          showDocxImportNotification(docs, jumpToPage);
          onInsertLinkedSubPage(result.id);
          busyRef.current = false;
          close();
          return;
        }
        finishBusy();
        return;
      }
      await onKeepAttachment();
      if (!mountedRef.current) {
        finishBusy();
        return;
      }
      busyRef.current = false;
      close();
    } catch {
      if (mountedRef.current) setErrorReason("unknown");
      finishBusy();
    }
  };

  return (
    <Modal
      open
      title={t["com.myoxus.office.insert-dialog.title"]()}
      withoutCloseButton={busy}
      persistent={busy}
      contentOptions={{
        ["data-testid" as string]: "office-file-insert-dialog",
        "aria-label": t["com.myoxus.office.insert-dialog.title"](),
      }}
      onOpenChange={(open: boolean) => {
        if (!open && !busy) {
          setPassword("");
          close();
        }
      }}
    >
      <Stack>
        <Group justify="space-between" wrap="nowrap">
          <MyoxusText truncate="end">{file.name}</MyoxusText>
          {formatBadge ? <Badge>{formatBadge}</Badge> : null}
        </Group>

        {busy ? (
          <Group>
            <MyoxusLoader />
            <MyoxusText>
              {t["com.myoxus.import.status.importing.title"]()}
            </MyoxusText>
          </Group>
        ) : (
          <Stack>
            <SelectableCardRow
              type="button"
              data-testid="office-insert-choice-blocks"
              selected={selected === "insert"}
              onClick={() => void runChoice("insert")}
            >
              <Stack>
                <Group justify="space-between" wrap="nowrap">
                  <Title order={6}>
                    {t["com.myoxus.office.insert-dialog.insert-here.title"]()}
                  </Title>
                  <Badge>
                    {t["com.myoxus.office.insert-dialog.recommended"]()}
                  </Badge>
                </Group>
                <MyoxusText tone="secondary" typographySlot="body-small">
                  {t[
                    "com.myoxus.office.insert-dialog.insert-here.description"
                  ]()}
                </MyoxusText>
              </Stack>
            </SelectableCardRow>

            <SelectableCardRow
              type="button"
              data-testid="office-insert-choice-subpage"
              selected={selected === "subpage"}
              onClick={() => void runChoice("subpage")}
            >
              <Stack>
                <Title order={6}>
                  {t["com.myoxus.office.insert-dialog.sub-page.title"]()}
                </Title>
                <MyoxusText tone="secondary" typographySlot="body-small">
                  {t["com.myoxus.office.insert-dialog.sub-page.description"]()}
                </MyoxusText>
              </Stack>
            </SelectableCardRow>

            <SelectableCardRow
              type="button"
              data-testid="office-insert-choice-attachment"
              selected={selected === "attachment"}
              onClick={() => void runChoice("attachment")}
            >
              <Stack>
                <Title order={6}>
                  {t["com.myoxus.office.insert-dialog.keep-attachment.title"]()}
                </Title>
                <MyoxusText tone="secondary" typographySlot="body-small">
                  {t[
                    "com.myoxus.office.insert-dialog.keep-attachment.description"
                  ]()}
                </MyoxusText>
              </Stack>
            </SelectableCardRow>
          </Stack>
        )}

        {errorReason ? (
          <Stack>
            <Notice
              tone={errorReason === "password_required" ? "warning" : "error"}
              title={
                needsPassword
                  ? t["com.myoxus.office.password.title"]()
                  : t["com.myoxus.import.status.failed.title"]()
              }
            >
              {t[
                (selected === "subpage" ? subpageErrorKeys : insertErrorKeys)[
                  errorReason
                ]
              ]()}
            </Notice>
            {needsPassword && !busy ? (
              <Stack data-testid="office-insert-password-form">
                <PasswordInput
                  value={password}
                  onChange={setPassword}
                  onEnter={(value) => {
                    if (value) void runChoice(selected, value);
                  }}
                  placeholder={t["com.myoxus.office.password.placeholder"]()}
                  aria-label={t["com.myoxus.office.password.placeholder"]()}
                  status={
                    errorReason === "invalid_password" ? "error" : "default"
                  }
                  autoComplete="off"
                  data-testid="office-insert-password-input"
                />
                <Button
                  variant="primary"
                  disabled={!password}
                  data-testid="office-insert-password-submit"
                  onClick={() => {
                    if (password) void runChoice(selected, password);
                  }}
                >
                  {t["com.myoxus.office.password.unlock"]()}
                </Button>
              </Stack>
            ) : null}
          </Stack>
        ) : null}

        <DialogFooterActions>
          <Button
            disabled={busy}
            onClick={() => {
              setPassword("");
              close();
            }}
          >
            {t["Cancel"]()}
          </Button>
        </DialogFooterActions>
      </Stack>
    </Modal>
  );
}
