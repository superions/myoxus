// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import { LiveData, useLiveData } from "@myoxus/infra";
import {
  Button,
  Group,
  MyoxusLoader,
  MyoxusText,
  Notice,
  Stack,
  Text,
  notify,
} from "@myoxus/ui-facade";
import { nanoid } from "nanoid";
import type { RefObject } from "react";
import type { Workspace } from "../workspace";
import { ConversionDiagnostics } from "./conversion-diagnostics";
import {
  DocxExportError,
  runServerOfficeExport,
  type DocxExportFailure,
  type DocxExportOptions,
  type DocxExportPhase,
  type DocxExportResult,
  type OfficeExportFormat,
} from "./run-server-docx-export";

type ExportState =
  | { phase: DocxExportPhase }
  | { phase: "complete"; result: DocxExportResult }
  | { phase: "error"; reason: DocxExportFailure };

const wordPhaseKeys = {
  sync: "com.myoxus.export.word.syncing",
  prepare: "com.myoxus.export.word.preparing",
  save: "com.myoxus.export.word.saving",
} as const;

const odtPhaseKeys = {
  sync: "com.myoxus.export.word.syncing",
  prepare: "com.myoxus.export.odt.preparing",
  save: "com.myoxus.export.odt.saving",
} as const;

const wordErrorKeys = {
  unavailable: "com.myoxus.export.word.unavailable",
  mode: "com.myoxus.export.word.mode",
  permission: "com.myoxus.no-permission",
  sync: "com.myoxus.export.word.sync-failed",
  connection: "com.myoxus.export.word.connection",
  conversion: "com.myoxus.export.word.conversion-failed",
  empty: "com.myoxus.export.word.empty",
  size: "com.myoxus.export.word.size",
  save: "com.myoxus.export.word.save-failed",
  update: "com.myoxus.export.word.update-required",
} as const;

const odtErrorKeys = {
  unavailable: "com.myoxus.export.odt.unavailable",
  mode: "com.myoxus.export.odt.mode",
  permission: "com.myoxus.no-permission",
  sync: "com.myoxus.export.odt.sync-failed",
  connection: "com.myoxus.export.odt.connection",
  conversion: "com.myoxus.export.odt.conversion-failed",
  empty: "com.myoxus.export.odt.empty",
  size: "com.myoxus.export.word.size",
  save: "com.myoxus.export.word.save-failed",
  update: "com.myoxus.export.odt.update-required",
} as const;

function OfficeExportNotification({
  format,
  state,
  title,
  workspaceName,
  retry,
  dismiss,
  id,
}: {
  format: OfficeExportFormat;
  state: LiveData<ExportState>;
  title: string;
  workspaceName: string;
  retry: () => void;
  dismiss: () => void;
  id: string;
}) {
  const current = useLiveData(state);
  const t = useI18n();
  const savedLabel =
    format === "odt"
      ? t["com.myoxus.export.odt.saved"]()
      : t["com.myoxus.export.word.saved"]();
  const providedLabel = t["com.myoxus.export.word.provided"]();
  const failedLabel =
    format === "odt"
      ? t["com.myoxus.export.odt.failed"]()
      : t["com.myoxus.export.word.failed"]();
  return (
    <Stack
      data-testid={
        format === "odt" ? "odt-export-status" : "docx-export-status"
      }
      data-docx-export-id={id}
      role="status"
      aria-live="polite"
    >
      <Text>
        {current.phase === "complete" ? current.result.filename : title}
      </Text>
      <MyoxusText tone="secondary">{workspaceName}</MyoxusText>
      {current.phase === "complete" ? (
        <>
          <Notice
            tone={current.result.warnings.length ? "warning" : "success"}
            title={
              current.result.warnings.length
                ? t["com.myoxus.conversion.limited"]()
                : current.result.outcome === "saved"
                  ? savedLabel
                  : providedLabel
            }
          >
            {current.result.warnings.length > 0 && (
              <Text>
                {current.result.outcome === "saved"
                  ? savedLabel
                  : providedLabel}
              </Text>
            )}
            {current.result.warnings.length > 0 && (
              <ConversionDiagnostics warnings={current.result.warnings} />
            )}
          </Notice>
          <Button variant="primary" onClick={dismiss}>
            {t.Complete()}
          </Button>
        </>
      ) : current.phase === "error" ? (
        <>
          <Notice tone="error" title={failedLabel}>
            {format === "odt"
              ? t[odtErrorKeys[current.reason]]()
              : t[wordErrorKeys[current.reason]]()}
          </Notice>
          {["unavailable", "mode", "permission", "update"].includes(
            current.reason,
          ) ? (
            <Button variant="primary" onClick={dismiss}>
              {t.Complete()}
            </Button>
          ) : (
            <Button variant="primary" onClick={retry}>
              {t.Retry()}
            </Button>
          )}
        </>
      ) : (
        <Group>
          <MyoxusLoader />
          <Text>
            {format === "odt"
              ? t[odtPhaseKeys[current.phase]]()
              : t[wordPhaseKeys[current.phase]]()}
          </Text>
        </Group>
      )}
    </Stack>
  );
}

// Menus can remount while a request runs. Key admission to the workspace,
// document, and format so DOCX and ODT exports remain independent.
const active = new WeakMap<
  Workspace,
  Map<string, { attempt: Promise<void>; show: () => void }>
>();
const notices = new WeakMap<Workspace, Map<string, string>>();

export function startOfficeExport(
  format: OfficeExportFormat,
  options: DocxExportOptions,
  returnFocusRef?: RefObject<HTMLElement | null>,
): Promise<void> {
  const key = `${options.page.id}:${format}`;
  let workspace = active.get(options.workspace);
  if (!workspace) {
    workspace = new Map();
    active.set(options.workspace, workspace);
  }
  const requests = workspace;
  const previous = workspace.get(key);
  if (previous) {
    previous.show();
    return previous.attempt;
  }
  const id = `${format}-export-${nanoid()}`;
  let ownedNotices = notices.get(options.workspace);
  if (!ownedNotices) {
    ownedNotices = new Map();
    notices.set(options.workspace, ownedNotices);
  }
  const currentNotices = ownedNotices;
  const oldNotice = ownedNotices.get(key);
  ownedNotices.set(key, id);
  if (oldNotice) notify.dismiss(oldNotice);
  const state = new LiveData<ExportState>({ phase: "sync" });
  const dismiss = () => {
    notify.dismiss(id);
    if (returnFocusRef?.current?.isConnected) returnFocusRef.current.focus();
  };
  let noticeVisible = false;
  const showNotice = () => {
    if (noticeVisible) return;
    noticeVisible = true;
    currentNotices.set(key, id);
    notify(
      {
        message: (
          <OfficeExportNotification
            format={format}
            id={id}
            state={state}
            title={options.page.meta?.title || `export.${format}`}
            workspaceName={options.workspace.name$.value ?? ""}
            dismiss={dismiss}
            retry={() => {
              notify.dismiss(id);
              void startOfficeExport(format, options, returnFocusRef);
            }}
          />
        ),
        onDismiss: () => {
          noticeVisible = false;
          if (currentNotices.get(key) === id) currentNotices.delete(key);
          const notification = document
            .querySelector(`[data-docx-export-id="${id}"]`)
            ?.closest('[role="alert"]');
          // Only a user closing the focused result returns to its trigger.
          // Background save cancellation must not steal editor focus.
          if (
            notification?.contains(document.activeElement) &&
            returnFocusRef?.current?.isConnected
          )
            returnFocusRef.current.focus();
        },
      },
      { id, duration: 0 },
    );
  };
  showNotice();
  const attempt = (async () => {
    try {
      const result = await runServerOfficeExport(
        { ...options, format },
        (phase) => state.next({ phase }),
      );
      if (result.outcome === "cancelled") {
        notify.dismiss(id);
      } else {
        state.next({ phase: "complete", result });
        if (result.warnings.length > 0) showNotice();
      }
    } catch (cause) {
      state.next({
        phase: "error",
        reason: cause instanceof DocxExportError ? cause.reason : "conversion",
      });
      showNotice();
    }
  })();
  const entry = { attempt, show: showNotice };
  workspace.set(key, entry);
  void attempt.finally(() => {
    if (requests.get(key) === entry) requests.delete(key);
  });
  return attempt;
}

export function startDocxExport(
  options: DocxExportOptions,
  returnFocusRef?: RefObject<HTMLElement | null>,
): Promise<void> {
  return startOfficeExport("docx", options, returnFocusRef);
}
