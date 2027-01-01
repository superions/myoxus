// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import { ChevronDownIcon } from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Menu,
  MenuItem,
  MenuScrollableSection,
  MenuSeparator,
  MyoxusText,
} from "@myoxus/ui-facade";
import { addressName, type WorkbookSession } from "@virgultum/content/workbook";

/** Keep an imported value distinct from a recalculated result. A withheld
 * value must not be reconstructed from the import or from a previous view. */
export function SavedResult({ session }: { session: WorkbookSession }) {
  const t = useI18n();
  const { edit, selectedCell: cell, viewport, info } = session;
  if (
    info?.preview ||
    edit.pending ||
    !cell ||
    viewport?.pending ||
    cell.result === "LITERAL" ||
    cell.result === "CURRENT"
  )
    return null;
  const excel = cell.preservedOnly || cell.result === "REQUIRES_EXCEL";
  const missing = cell.kind === "EMPTY";
  const value =
    cell.display ||
    cell.entry ||
    cell.text ||
    String(cell.number ?? cell.boolean ?? cell.error ?? "");
  const label = missing
    ? t["com.myoxus.workbook.missing"]()
    : t["com.myoxus.workbook.last-saved"]() + " · " + value;
  return (
    <MyoxusText
      role="status"
      tone="secondary"
      typographySlot="body-small"
      truncate="end"
      maw={session.viewportWidth >= 1100 ? "25%" : "19%"}
      title={
        excel
          ? t["com.myoxus.workbook.requires-excel"]() + " · " + label
          : label
      }
    >
      {label}
    </MyoxusText>
  );
}

export function Results({
  session,
  quiet = false,
}: {
  session: WorkbookSession;
  quiet?: boolean;
}) {
  const t = useI18n();
  const { clipboard, fill } = session.edit;
  if (fill.target) {
    const { row, column, rows, columns } = fill.target;
    const first = addressName(fill.target);
    const last = addressName({
      row: row + rows - 1,
      column: column + columns - 1,
    });
    return (
      <Badge role="status">{first === last ? first : first + ":" + last}</Badge>
    );
  }
  if (clipboard.busy || clipboard.copied)
    return (
      <Badge role="status">
        {clipboard.busy ? t["Loading"]() : t["com.myoxus.workbook.copied"]()}
      </Badge>
    );
  if (session.edit.pending)
    return (
      <Badge role="status">
        {session.edit.saving
          ? t["com.myoxus.workbook.saving"]()
          : t["com.myoxus.workbook.editing"]()}
      </Badge>
    );
  if (session.info?.preview)
    return <Badge>{t["com.myoxus.workbook.preview"]()}</Badge>;

  const { edit, info, selectedCell: cell } = session;
  if (!info || edit.retained) return null;
  const findings = info.sheets.flatMap(
    (sheet) => sheet.findings?.map((item) => ({ sheet, ...item })) ?? [],
  );
  const labels = {
    PRESERVED_MISSING: t["com.myoxus.import.xlsx.preserved-missing"](),
    PRESERVED_CACHED: t["com.myoxus.import.xlsx.preserved-cached"](),
    MISSING: t["com.myoxus.workbook.missing"](),
    CACHED: t["com.myoxus.import.xlsx.cached"](),
    DRAWING: t["com.myoxus.import.xlsx.objects"](),
  };
  const limited =
    info.unsupportedFeatures || findings.some((f) => f.kind !== "CACHED");
  const empty = info.sheets.every((s) => !s.rowCount && !s.columnCount);
  const state =
    cell?.result && cell.result !== "LITERAL" ? cell.result : info.calculation;
  const status = {
    CURRENT: t["com.myoxus.workbook.current"](),
    PENDING: t["com.myoxus.workbook.pending"](),
    REQUIRES_EXCEL: t["com.myoxus.workbook.requires-excel"](),
    MISSING: t["com.myoxus.workbook.missing"](),
    UPDATED: t["com.myoxus.workbook.updated"](),
    IMPORTED: empty
      ? t["com.myoxus.workbook.saved"]()
      : t["com.myoxus.workbook.imported"](),
  }[state];
  const saved = edit.savedRevision === info.revisionId && state === "UPDATED";
  const label = session.stale
    ? t["com.myoxus.workbook.offline"]()
    : session.viewport?.pending
      ? t["Loading"]()
      : cell?.preservedOnly
        ? t["com.myoxus.workbook.requires-excel"]()
        : saved
          ? t["com.myoxus.workbook.committed"]()
          : status;
  const canCalculate =
    !info.calcTable && edit.enabled && !empty && !session.stale;
  const calm =
    quiet &&
    !session.stale &&
    !session.viewport?.pending &&
    !cell?.preservedOnly &&
    !limited &&
    (state === "CURRENT" || state === "UPDATED" || state === "IMPORTED");
  if (calm) return null;
  if (!canCalculate && !findings.length)
    return (
      <Badge title={limited ? t["com.myoxus.workbook.limited"]() : label}>
        {label}
      </Badge>
    );
  return (
    <Menu
      title={t["com.myoxus.workbook.results"]()}
      items={
        <>
          {canCalculate && (
            <MenuItem onSelect={() => edit.recalculate()}>
              {t["com.myoxus.workbook.recalculate"]()}
            </MenuItem>
          )}
          {canCalculate && findings.length > 0 && <MenuSeparator />}
          {findings.length > 0 && (
            <MenuScrollableSection>
              {findings.map(({ sheet, kind, count, address }) => (
                <MenuItem
                  key={sheet.id + kind}
                  suffix={sheet.name + " · " + address}
                  onSelect={() => {
                    if (
                      session.info?.revisionId !== info.revisionId ||
                      session.edit.guarded
                    )
                      return;
                    session.switchSheet(sheet.id);
                    void session.jump(address);
                  }}
                >
                  {labels[kind]} · {count}
                </MenuItem>
              ))}
            </MenuScrollableSection>
          )}
        </>
      }
    >
      <Button
        size="small"
        variant="plain"
        suffix={<ChevronDownIcon />}
        title={limited ? t["com.myoxus.workbook.limited"]() : label}
        aria-label={`${t["com.myoxus.workbook.results"]()} · ${label}`}
      >
        {label}
      </Button>
    </Menu>
  );
}
