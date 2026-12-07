// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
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
  PptxExportError,
  runServerPptxExport,
  type PptxExportFailure,
  type PptxExportOptions,
  type PptxExportPhase,
  type PptxExportResult,
} from "./run-server-pptx-export";

type ExportState =
  | { phase: PptxExportPhase }
  | { phase: "complete"; result: PptxExportResult }
  | { phase: "error"; reason: PptxExportFailure };

function pptxExportPhaseText(
  t: ReturnType<typeof useI18n>,
  phase: PptxExportPhase,
): string {
  switch (phase) {
    case "sync":
      return t["com.myoxus.export.word.syncing"]();
    case "prepare":
      return t["com.myoxus.export.pptx.preparing"]();
    case "save":
      return t["com.myoxus.export.pptx.saving"]();
  }
}

function pptxExportErrorText(
  t: ReturnType<typeof useI18n>,
  reason: PptxExportFailure,
): string {
  switch (reason) {
    case "unavailable":
      return t["com.myoxus.export.pptx.unavailable"]();
    case "mode":
      return t["com.myoxus.export.pptx.mode"]();
    case "permission":
      return t["com.myoxus.no-permission"]();
    case "sync":
      return t["com.myoxus.export.pptx.sync-failed"]();
    case "connection":
      return t["com.myoxus.export.pptx.connection"]();
    case "conversion":
      return t["com.myoxus.export.pptx.conversion-failed"]();
    case "empty":
      return t["com.myoxus.export.pptx.empty"]();
    case "size":
      return t["com.myoxus.export.word.size"]();
    case "save":
      return t["com.myoxus.export.word.save-failed"]();
    case "update":
      return t["com.myoxus.export.pptx.update-required"]();
  }
}

function PptxExportNotification({
  state,
  title,
  workspaceName,
  retry,
  dismiss,
  id,
}: {
  state: LiveData<ExportState>;
  title: string;
  workspaceName: string;
  retry: () => void;
  dismiss: () => void;
  id: string;
}) {
  const current = useLiveData(state);
  const t = useI18n();
  return (
    <Stack
      data-testid="pptx-export-status"
      data-pptx-export-id={id}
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
                  ? t["com.myoxus.export.pptx.saved"]()
                  : t["com.myoxus.export.word.provided"]()
            }
          >
            {current.result.warnings.length > 0 && (
              <Text>
                {current.result.outcome === "saved"
                  ? t["com.myoxus.export.pptx.saved"]()
                  : t["com.myoxus.export.word.provided"]()}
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
          <Notice tone="error" title={t["com.myoxus.export.pptx.failed"]()}>
            {pptxExportErrorText(t, current.reason)}
          </Notice>
          {["unavailable", "mode", "empty", "permission", "update"].includes(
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
          <Text>{pptxExportPhaseText(t, current.phase)}</Text>
        </Group>
      )}
    </Stack>
  );
}

const active = new WeakMap<
  Workspace,
  Map<string, { attempt: Promise<void>; show: () => void }>
>();
const notices = new WeakMap<Workspace, Map<string, string>>();

export function startPptxExport(
  options: PptxExportOptions,
  returnFocusRef?: RefObject<HTMLElement | null>,
): Promise<void> {
  let workspace = active.get(options.workspace);
  if (!workspace) {
    workspace = new Map();
    active.set(options.workspace, workspace);
  }
  const requests = workspace;
  const previous = workspace.get(options.page.id);
  if (previous) {
    previous.show();
    return previous.attempt;
  }

  const id = `pptx-export-${nanoid()}`;
  let ownedNotices = notices.get(options.workspace);
  if (!ownedNotices) {
    ownedNotices = new Map();
    notices.set(options.workspace, ownedNotices);
  }
  const currentNotices = ownedNotices;
  const oldNotice = ownedNotices.get(options.page.id);
  ownedNotices.set(options.page.id, id);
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
    currentNotices.set(options.page.id, id);
    notify(
      {
        message: (
          <PptxExportNotification
            id={id}
            state={state}
            title={options.page.meta?.title || "presentation.pptx"}
            workspaceName={options.workspace.name$.value ?? ""}
            dismiss={dismiss}
            retry={() => {
              notify.dismiss(id);
              void startPptxExport(options, returnFocusRef);
            }}
          />
        ),
        onDismiss: () => {
          noticeVisible = false;
          if (currentNotices.get(options.page.id) === id)
            currentNotices.delete(options.page.id);
          const notification = document
            .querySelector(`[data-pptx-export-id="${id}"]`)
            ?.closest('[role="alert"]');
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
      const result = await runServerPptxExport(options, (phase) =>
        state.next({ phase }),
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
        reason: cause instanceof PptxExportError ? cause.reason : "conversion",
      });
      showNotice();
    }
  })();

  const entry = { attempt, show: showNotice };
  workspace.set(options.page.id, entry);
  void attempt.finally(() => {
    if (requests.get(options.page.id) === entry)
      requests.delete(options.page.id);
  });
  return attempt;
}
