// SPDX-License-Identifier: AGPL-3.0-or-later
import { useExportWorkbook } from "../../../components/hooks/myoxus/use-export-page";
import type { WorkbookImportAttempt } from "../../../modules/workbook/import";
import { useI18n } from "@myoxus/i18n";
import { DownloadIcon, FileIconXlsxIcon, TableIcon } from "@myoxus/icons/react";
import * as UI from "@myoxus/ui-facade";

type Complete = Extract<WorkbookImportAttempt, { status: "complete" }>;
type Open = (sheetId?: string, address?: string) => void;

function Summary({
  result,
  onOpen,
  onRetry,
}: {
  result: Complete;
  onOpen: Open;
  onRetry: () => void;
}) {
  const t = useI18n();
  const { download, busy } = useExportWorkbook(result.id);
  const info = result.info;
  if (!info)
    return (
      <>
        <UI.Notice
          tone="warning"
          title={t["com.myoxus.import.status.success.title"]()}
        >
          {t["com.myoxus.import.xlsx.sync"]()}
        </UI.Notice>
        <UI.Button onClick={onRetry}>{t["Retry"]()}</UI.Button>
      </>
    );
  const labels = {
    PRESERVED_MISSING: t["com.myoxus.import.xlsx.preserved-missing"](),
    PRESERVED_CACHED: t["com.myoxus.import.xlsx.preserved-cached"](),
    MISSING: t["com.myoxus.workbook.missing"](),
    CACHED: t["com.myoxus.import.xlsx.cached"](),
    DRAWING: t["com.myoxus.import.xlsx.objects"](),
  };
  const sheets = info.sheets.filter((s) => s.visibility === "VISIBLE");
  const limited =
    info.unsupportedFeatures ||
    info.signed ||
    sheets.some((s) => s.findings.some((f) => f.kind !== "CACHED"));
  return (
    <>
      <UI.Notice
        tone={limited ? "warning" : "success"}
        title={t["com.myoxus.import.status.success.title"]()}
      >
        {t["com.myoxus.import.xlsx.summary"]({
          count: String(info.sheets.length),
          visible: String(sheets.length),
        })}
        {info.signed && (
          <UI.Text>{t["com.myoxus.import.xlsx.signed"]()}</UI.Text>
        )}
        {info.unsupportedFeatures && (
          <UI.Text>{t["com.myoxus.workbook.limited"]()}</UI.Text>
        )}
      </UI.Notice>
      <UI.Scrollable.Viewport
        autosize
        maxHeight="32vh"
        offsetScrollbars="present"
      >
        <UI.Stack gap="sm">
          {sheets.map((sheet) => (
            <UI.Stack gap="xs" key={sheet.id}>
              <UI.Group>
                <UI.Button
                  variant="secondary"
                  prefix={<TableIcon />}
                  onClick={() => onOpen(sheet.id)}
                >
                  {sheet.name}
                </UI.Button>
              </UI.Group>
              {sheet.findings.map((f) => (
                <UI.Group
                  key={f.kind}
                  justify="space-between"
                  wrap="nowrap"
                  gap="xs"
                >
                  <UI.MyoxusText typographySlot="body-small">
                    {labels[f.kind]} · {f.count}
                  </UI.MyoxusText>
                  <UI.Button
                    size="small"
                    variant="secondary"
                    aria-label={
                      sheet.name + " · " + labels[f.kind] + " · " + f.address
                    }
                    onClick={() => onOpen(sheet.id, f.address)}
                  >
                    {f.address}
                  </UI.Button>
                </UI.Group>
              ))}
            </UI.Stack>
          ))}
        </UI.Stack>
      </UI.Scrollable.Viewport>
      <UI.DialogFooterActions>
        {info.actions.some((action) => action === "DOWNLOAD") && (
          <UI.Button
            prefix={<DownloadIcon />}
            disabled={busy}
            onClick={() => void download({ selection: "original" })}
          >
            {t["com.myoxus.workbook.download-original"]()}
          </UI.Button>
        )}
        <UI.Button variant="primary" onClick={() => onOpen()}>
          {t["com.myoxus.database.document_link.open"]()}
        </UI.Button>
      </UI.DialogFooterActions>
    </>
  );
}

export function XlsxImportStatus({
  attempt,
  onOpen,
  onCancel,
  onRetry,
  onSelect,
}: {
  attempt: WorkbookImportAttempt;
  onOpen: Open;
  onCancel: () => void;
  onRetry: () => void;
  onSelect: () => void;
}) {
  const t = useI18n();
  const errors = {
    format: t["com.myoxus.import.xlsx.format"](),
    permission: t["com.myoxus.import.text-doc.permission"](),
    size: t["com.myoxus.import.text-doc.size"](),
    quota: t["com.myoxus.import.xlsx.quota"](),
    unavailable: t["com.myoxus.import.xlsx.unavailable"](),
    uncertain: t["com.myoxus.import.xlsx.uncertain"](),
    failed: t["com.myoxus.import.status.failed.message"](),
  };
  return (
    <UI.Stack data-testid="xlsx-import-result" role="status" aria-live="polite">
      <UI.Group wrap="nowrap" gap="xs">
        <FileIconXlsxIcon />
        <UI.MyoxusText truncate="end">
          {attempt.status === "complete"
            ? attempt.title
            : (attempt.filename ?? t["com.myoxus.import.xlsx"]())}
        </UI.MyoxusText>
      </UI.Group>
      {attempt.status === "complete" ? (
        <Summary result={attempt} onOpen={onOpen} onRetry={onRetry} />
      ) : attempt.status === "error" ? (
        <>
          <UI.Notice
            tone={attempt.reason === "uncertain" ? "warning" : "error"}
            title={
              attempt.reason === "uncertain"
                ? t["com.myoxus.import.text-doc.unknown-title"]()
                : t["com.myoxus.import.status.failed.title"]()
            }
          >
            {errors[attempt.reason]}
          </UI.Notice>
          <UI.DialogFooterActions>
            <UI.Button onClick={onSelect}>
              {t["com.myoxus.workspace-import.choose-file"]()}
            </UI.Button>
            {attempt.filename &&
              attempt.reason !== "format" &&
              attempt.reason !== "size" && (
                <UI.Button variant="primary" onClick={onRetry}>
                  {t["Retry"]()}
                </UI.Button>
              )}
          </UI.DialogFooterActions>
        </>
      ) : (
        <>
          <UI.Group>
            <UI.MyoxusLoader />
            <UI.Text>
              {attempt.status === "selecting"
                ? t["com.myoxus.workspace-import.choose-file"]()
                : attempt.status === "reading"
                  ? t["com.myoxus.import.xlsx.reading"]()
                  : t["com.myoxus.import.status.importing.title"]()}
            </UI.Text>
          </UI.Group>
          {attempt.status !== "reading" && (
            <UI.Button onClick={onCancel}>{t["Cancel"]()}</UI.Button>
          )}
        </>
      )}
    </UI.Stack>
  );
}
