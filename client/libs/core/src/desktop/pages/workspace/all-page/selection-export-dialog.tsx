// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  FetchService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useEffect, useRef, useState } from "react";

/** Hold the menu's exact selection while the underlying inventory refreshes. */
export function SelectionExportDialog({
  docIds,
  onClose,
}: {
  docIds: string[];
  onClose: () => void;
}) {
  const t = useI18n();
  const server = useService(WorkspaceServerService).server;
  const workspaceId = useService(WorkspaceService).workspace.id;
  const [pageFormat, setFormat] = useState<"docx" | "pdf" | "markdown">("docx");
  const [phase, setPhase] = useState<"idle" | "fetching" | "saving">("idle");
  const [error, setError] = useState<string>();
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => active.current?.abort(), []);
  const close = () => {
    if (phase === "saving") return;
    active.current?.abort();
    onClose();
  };
  const submit = async () => {
    if (active.current || !server) return;
    const controller = new AbortController();
    const { signal } = controller;
    active.current = controller;
    setError(undefined);
    setPhase("fetching");
    try {
      const { fetchExportBlob, deliverExportBlob, ExportDownloadError } =
        await import("@myoxus/core/modules/file-export/deliver-file");
      signal.throwIfAborted();
      try {
        const { response, blob } = await fetchExportBlob(
          server.scope.get(FetchService),
          `/api/workspaces/${encodeURIComponent(workspaceId)}/export/selection`,
          {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({ docIds, pageFormat }),
            throwOnHttpError: false,
            timeout: 300_000,
            signal,
          },
        );
        signal.throwIfAborted();
        const outcome = await deliverExportBlob(
          blob,
          "Myoxus.zip",
          "zip",
          () => setPhase("saving"),
          signal,
        );
        if (signal.aborted || outcome === "cancelled") return;
        if (Number(response.headers.get("x-myoxus-export-warnings")) > 0) {
          UI.notify.warning({
            title: "Myoxus.zip",
            message: t["com.myoxus.export.selection.warnings"](),
          });
        }
        onClose();
      } catch (e) {
        if (signal.aborted) return;
        const status = e instanceof ExportDownloadError ? e.status : 0;
        setError(
          [401, 403, 404].includes(status)
            ? t["com.myoxus.export.selection.access"]()
            : status === 412
              ? t["com.myoxus.export.selection.template"]()
              : status === 413
                ? t["com.myoxus.export.selection.size"]()
                : status === 424
                  ? t["com.myoxus.export.selection.asset"]()
                  : status === 422
                    ? t["com.myoxus.export.selection.conversion"]()
                    : t["com.myoxus.export.selection.failed"](),
        );
      }
    } catch {
      if (!signal.aborted) setError(t["com.myoxus.export.selection.failed"]());
    } finally {
      active.current = null;
      if (!signal.aborted) setPhase("idle");
    }
  };
  const busy = phase !== "idle";
  return (
    <UI.Modal
      open
      width="sm"
      title={t["com.myoxus.export.selection.title"]({
        count: String(docIds.length),
      })}
      persistent={phase === "saving"}
      withoutCloseButton={phase === "saving"}
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <UI.Stack gap="md">
        <UI.Stack gap="xs">
          <UI.MyoxusText>
            {t["com.myoxus.export.selection.pages"]()}
          </UI.MyoxusText>
          <UI.MyoxusSegmentedControl
            aria-label={t["com.myoxus.export.selection.pages"]()}
            layout="fluid"
            disabled={busy}
            value={pageFormat}
            data={[
              { value: "docx", label: "Word" },
              { value: "pdf", label: "PDF" },
              { value: "markdown", label: "Markdown" },
            ]}
            onChange={(value) => {
              if (value === "docx" || value === "pdf" || value === "markdown") {
                setFormat(value);
                setError(undefined);
              }
            }}
          />
          <UI.MyoxusText tone="secondary">
            {t[`com.myoxus.export.selection.${pageFormat}`]()}
          </UI.MyoxusText>
        </UI.Stack>
        <UI.MyoxusText>
          {t["com.myoxus.export.selection.other"]()}
        </UI.MyoxusText>
        {error && (
          <UI.Alert
            color="myoxusError"
            title={t["com.myoxus.editor.resource.download-failed"]()}
          >
            {error}
          </UI.Alert>
        )}
        <UI.DialogFooterActions>
          <UI.Button disabled={phase === "saving"} onClick={close}>
            {t["Cancel"]()}
          </UI.Button>
          <UI.Button
            variant="primary"
            disabled={!server || busy}
            onClick={() => void submit()}
          >
            {busy
              ? t["com.myoxus.export.selection.busy"]()
              : t["com.myoxus.export.selection.download"]()}
          </UI.Button>
        </UI.DialogFooterActions>
      </UI.Stack>
    </UI.Modal>
  );
}
