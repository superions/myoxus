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
  type PptxImportErrorReason,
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

import {
  isPageConvertibleOfficeFile,
  isSupportedPresentationFile,
  officeFileFormatBadge,
  presentationFileFormatBadge,
} from "../../../editor/virgultum/doc-editor/office-block-insert";
import { showDocxImportNotification } from "./docx-result";
import {
  formatPptxImportErrorMessage,
  showPptxImportNotification,
} from "./pptx-result";

type InsertChoice = "text_doc" | "insert" | "subpage" | "attachment";

const subpageErrorKeys = {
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

const insertErrorKeys = {
  ...subpageErrorKeys,
  format: "com.myoxus.import.text-doc.page-format",
  permission: "com.myoxus.no-permission",
  unknown: "com.myoxus.import.status.failed.message",
} as const satisfies Record<DocxImportErrorReason, string>;

const pageSubpageErrorKeys = {
  ...subpageErrorKeys,
  format: "com.myoxus.import.text-doc.page-format",
} as const satisfies Record<DocxImportErrorReason, string>;

/**
 * Workspace-lifecycle dialog shown when a single Office document or PowerPoint
 * presentation is dropped or pasted onto a writable online cloud Page.
 *
 * - Word/ODT/RTF documents default to storing as a linked native Text document,
 *   with secondary options for direct editable block insertion, linked Myoxus
 *   page creation (for `.docx`/`.doc`/`.odt`/`.fodt`/`.rtf`), or keeping the
 *   original file attachment.
 * - PowerPoint presentations (`.pptx`, `.potx`, `.ppsx`, `.ppt`, `.pot`, `.pps`)
 *   offer importing as a linked editable presentation (Edgeless deck) or
 *   keeping the original file attachment.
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
  const isPresentation = isSupportedPresentationFile(file);
  const canConvertToPage = !isPresentation && isPageConvertibleOfficeFile(file);
  const [selected, setSelected] = useState<InsertChoice>(
    isPresentation ? "subpage" : "text_doc",
  );
  const [busy, setBusy] = useState(false);
  const [password, setPassword] = useState("");
  const [errorReason, setErrorReason] = useState<DocxImportErrorReason | null>(
    null,
  );
  const [pptxErrorReason, setPptxErrorReason] =
    useState<PptxImportErrorReason | null>(null);
  const busyRef = useRef(false);
  const mountedRef = useRef(true);
  const abortRef = useRef<AbortController | null>(null);
  const formatBadge = isPresentation
    ? presentationFileFormatBadge(file.name, file.type)
    : officeFileFormatBadge(file.name, file.type);
  const needsPassword =
    !isPresentation &&
    (errorReason === "password_required" || errorReason === "invalid_password");
  const isUncertainOutcome =
    errorReason === "unknown" &&
    (selected === "text_doc" || selected === "subpage");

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
    setPptxErrorReason(null);
    setPassword("");
    setBusy(true);
    try {
      if (choice === "insert" && canConvertToPage) {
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
      if (choice === "subpage" && isPresentation) {
        const existingAttempt = docs.pptxImport$?.value ?? null;
        if (
          existingAttempt?.status === "selecting" ||
          existingAttempt?.status === "importing"
        ) {
          setPptxErrorReason("unavailable");
          finishBusy();
          return;
        }
        if (
          existingAttempt?.status === "error" &&
          existingAttempt.reason === "unknown"
        ) {
          setPptxErrorReason("unknown");
          finishBusy();
          return;
        }
        const priorAttemptId = existingAttempt?.attemptId;
        const originPath = workbench.location$.value.pathname;
        const result = await docs.importPptx(async () => file, originPath);
        if (!result || result.attemptId === priorAttemptId) {
          finishBusy();
          return;
        }
        if (!mountedRef.current) {
          if (result.status === "complete" || result.status === "error") {
            showPptxImportNotification(docs, jumpToPage);
          }
          finishBusy();
          return;
        }
        if (result.status === "error") {
          setPptxErrorReason(result.reason);
          showPptxImportNotification(docs, jumpToPage);
          finishBusy();
          return;
        }
        if (result.status === "complete") {
          showPptxImportNotification(docs, jumpToPage);
          onInsertLinkedSubPage(result.id);
          busyRef.current = false;
          close();
          return;
        }
        finishBusy();
        return;
      }
      if (choice === "text_doc" || (choice === "subpage" && canConvertToPage)) {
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
        const importMode = choice === "text_doc" ? "text_doc" : "page";
        const result = await docs.importDocx(async () => file, originPath, {
          mode: importMode,
          ...(submittedPassword !== undefined
            ? { password: submittedPassword }
            : {}),
        });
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
          if (result.reason === "unknown") {
            // Retain unknown-outcome attempts in the persistent toast host so
            // the user can inspect the workspace without blindly retrying.
            showDocxImportNotification(docs, jumpToPage);
          } else {
            // Deterministic errors (including password prompts) are handled
            // inline inside this dialog without duplicating a toast notice.
            docs.dismissDocxImportResult(result.attemptId);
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
      if (mountedRef.current) {
        if (isPresentation) setPptxErrorReason("unknown");
        else setErrorReason("unknown");
      }
      finishBusy();
    }
  };

  const dialogTitle = isPresentation
    ? t["com.myoxus.pptx.insert-dialog.title"]()
    : t["com.myoxus.office.insert-dialog.title"]();

  return (
    <Modal
      open
      title={dialogTitle}
      withoutCloseButton={busy}
      persistent={busy}
      contentOptions={{
        ["data-testid" as string]: "office-file-insert-dialog",
        "aria-label": dialogTitle,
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
            {!isPresentation ? (
              <SelectableCardRow
                type="button"
                data-testid="office-insert-choice-text-doc"
                selected={selected === "text_doc"}
                onClick={() => void runChoice("text_doc")}
              >
                <Stack>
                  <Group justify="space-between" wrap="nowrap">
                    <Title order={6}>
                      {t["com.myoxus.office.insert-dialog.text-doc.title"]()}
                    </Title>
                    <Badge>
                      {t["com.myoxus.office.insert-dialog.recommended"]()}
                    </Badge>
                  </Group>
                  <MyoxusText tone="secondary" typographySlot="body-small">
                    {t[
                      "com.myoxus.office.insert-dialog.text-doc.description"
                    ]()}
                  </MyoxusText>
                </Stack>
              </SelectableCardRow>
            ) : null}

            {canConvertToPage ? (
              <SelectableCardRow
                type="button"
                data-testid="office-insert-choice-blocks"
                selected={selected === "insert"}
                onClick={() => void runChoice("insert")}
              >
                <Stack>
                  <Title order={6}>
                    {t["com.myoxus.office.insert-dialog.insert-here.title"]()}
                  </Title>
                  <MyoxusText tone="secondary" typographySlot="body-small">
                    {t[
                      "com.myoxus.office.insert-dialog.insert-here.description"
                    ]()}
                  </MyoxusText>
                </Stack>
              </SelectableCardRow>
            ) : null}

            {isPresentation || canConvertToPage ? (
              <SelectableCardRow
                type="button"
                data-testid="office-insert-choice-subpage"
                selected={selected === "subpage"}
                onClick={() => void runChoice("subpage")}
              >
                <Stack>
                  <Group justify="space-between" wrap="nowrap">
                    <Title order={6}>
                      {isPresentation
                        ? t[
                            "com.myoxus.pptx.insert-dialog.linked-presentation.title"
                          ]()
                        : t["com.myoxus.office.insert-dialog.sub-page.title"]()}
                    </Title>
                    {isPresentation ? (
                      <Badge>
                        {t["com.myoxus.office.insert-dialog.recommended"]()}
                      </Badge>
                    ) : null}
                  </Group>
                  <MyoxusText tone="secondary" typographySlot="body-small">
                    {isPresentation
                      ? t[
                          "com.myoxus.pptx.insert-dialog.linked-presentation.description"
                        ]()
                      : t[
                          "com.myoxus.office.insert-dialog.sub-page.description"
                        ]()}
                  </MyoxusText>
                </Stack>
              </SelectableCardRow>
            ) : null}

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

        {pptxErrorReason ? (
          <Notice
            tone={pptxErrorReason === "unknown" ? "warning" : "error"}
            title={
              pptxErrorReason === "unknown"
                ? t["com.myoxus.import.text-doc.unknown-title"]()
                : t["com.myoxus.import.status.failed.title"]()
            }
          >
            {formatPptxImportErrorMessage(t, pptxErrorReason)}
          </Notice>
        ) : null}

        {errorReason ? (
          <Stack>
            <Notice
              tone={
                isUncertainOutcome || errorReason === "password_required"
                  ? "warning"
                  : "error"
              }
              title={
                isUncertainOutcome
                  ? t["com.myoxus.import.text-doc.unknown-title"]()
                  : needsPassword
                    ? t["com.myoxus.office.password.title"]()
                    : t["com.myoxus.import.status.failed.title"]()
              }
            >
              {t[
                (selected === "text_doc"
                  ? subpageErrorKeys
                  : selected === "subpage"
                    ? pageSubpageErrorKeys
                    : insertErrorKeys)[errorReason]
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
