// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  ArrowRightSmallIcon,
  ChevronDownIcon,
  ChevronUpIcon,
} from "@myoxus/icons/react";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  Button,
  IconButton,
  Center,
  Loading,
  MyoxusText,
  MyoxusTextInput,
  OverflowTabsList,
  Tabs,
  Stack,
  ToolbarSurface,
} from "@myoxus/ui-facade";
import {
  addressName,
  workbookExtension,
  WorkbookSession,
  type WorkbookHost,
  type WorkbookInfo,
} from "@virgultum/content/workbook";
import { Container } from "@virgultum/core/primitives/di";
import {
  useLayoutEffect,
  useEffect,
  useState,
  useSyncExternalStore,
} from "react";
import { EntryField, EditActions, EditProblem, FormulaHelp } from "./entry";
import { WorkbookGrid } from "./grid";

type WorkbookObserver = {
  onInfo?: (info?: WorkbookInfo, pending?: boolean) => void;
  guard?: (check: () => boolean) => () => void;
};
export function WorkbookView({
  host,
  target,
  onInfo,
  guard,
}: {
  host: WorkbookHost;
  target?: Parameters<WorkbookSession["open"]>[0];
} & WorkbookObserver) {
  const [generation, reload] = useState(0);
  const [mount, setMount] = useState<{
    host: WorkbookHost;
    generation: number;
    session: WorkbookSession;
  }>();
  useEffect(() => {
    const container = new Container();
    workbookExtension(host).setup(container);
    const session = container.provider().get(WorkbookSession);
    setMount({ host, generation, session });
    void session.open(target);
    return () => session.dispose();
  }, [host, generation, target]);
  return mount?.host === host && mount.generation === generation ? (
    <Reader
      onInfo={onInfo}
      guard={guard}
      session={mount.session}
      retry={() => reload((n) => n + 1)}
    />
  ) : (
    <Progress />
  );
}
function Progress() {
  const t = useI18n();
  return (
    <Center flex={1}>
      <Loading aria-label={t["Loading"]()} />
    </Center>
  );
}

function Reader({
  session,
  retry,
  onInfo,
  guard,
}: {
  session: WorkbookSession;
  retry: () => void;
} & WorkbookObserver) {
  useSyncExternalStore(session.subscribe, session.snapshot);
  const t = useI18n();
  const [expanded, setExpanded] = useState(false);
  const { info, view, edit, error } = session;
  const pending = edit.pending;
  useLayoutEffect(() => {
    if (!pending) return;
    const controller = new AbortController();
    window.addEventListener(
      "beforeunload",
      (event) => {
        if (!edit.pending) return;
        event.preventDefault();
        event.returnValue = true;
      },
      { signal: controller.signal },
    );
    const release = guard?.(() => {
      if (!edit.pending) return true;
      edit.refuse();
      return false;
    });
    return () => {
      controller.abort();
      release?.();
    };
  }, [guard, pending, edit]);
  // Clear the previous selection before the host paints another revision.
  useLayoutEffect(() => {
    if (!info || error || !onInfo) return;
    onInfo(info, pending);
    return () => onInfo();
  }, [info, error, onInfo, pending]);
  if (error) {
    const message = error instanceof Error ? error.message : "";
    return (
      <Center flex={1}>
        <Stack align="center">
          <MyoxusText role="alert">
            {message.includes("MIX_WORKBOOK_HEAD_CHANGED")
              ? t["com.myoxus.workbook.revision-changed"]()
              : message.includes("MIX_WORKBOOK_SHEET_LAYOUT_UNSUPPORTED")
                ? t["com.myoxus.workbook.layout-unsupported"]()
                : t["com.myoxus.workbook.unavailable"]()}
          </MyoxusText>
          <Button onClick={retry}>{t["Retry"]()}</Button>
          {info && info.sheets.length > 1 && <Sheets session={session} />}
        </Stack>
      </Center>
    );
  }
  if (!info || !view) return <Progress />;
  const expandLabel = expanded
    ? t["com.myoxus.workbook.collapse"]()
    : t["com.myoxus.workbook.expand"]();
  return (
    <Stack data-testid="workbook-editor" gap={0} flex="1 1 0" mih={0} miw={0}>
      <ToolbarSurface
        justify="flex-start"
        data-myoxus-ui-role="workbook-formula-bar"
      >
        <AddressField
          key={
            view.sheet.id +
            ":" +
            addressName(view.active) +
            ":" +
            session.revealVersion
          }
          session={session}
        />
        <EditActions session={session} />
        <EntryField session={session} field="formula" expanded={expanded} />
        <IconButton
          variant="plain"
          aria-label={expandLabel}
          tooltip={expandLabel}
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? <ChevronUpIcon /> : <ChevronDownIcon />}
        </IconButton>
      </ToolbarSurface>
      <FormulaHelp session={session} />
      <EditProblem session={session} />
      {session.addressError && (
        <MyoxusText role="alert" tone="danger">
          {session.addressError === "stale"
            ? t["com.myoxus.workbook.target-stale"]()
            : t["com.myoxus.workbook.address-invalid"]()}
        </MyoxusText>
      )}
      <WorkbookGrid key={view.sheet.id} session={session} />
      <Sheets session={session} />
    </Stack>
  );
}
function AddressField({ session }: { session: WorkbookSession }) {
  const t = useI18n();
  const [text, setText] = useState(addressName(session.view!.active));
  const go = t["com.myoxus.workbook.go"]();
  return (
    <MyoxusTextInput
      aria-label={t["com.myoxus.workbook.address"]()}
      value={session.edit.draft ? addressName(session.edit.draft.origin) : text}
      disabled={session.edit.pending}
      onChange={(value) => {
        session.clearAddressError();
        setText(value);
      }}
      autoSelect
      maxLength={14}
      status={session.addressError ? "error" : "default"}
      onEnter={(value) => void session.jump(value)}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          session.clearAddressError();
          setText(addressName(session.view!.active));
        }
      }}
      w="16ch"
      endFix={
        <IconButton
          variant="plain"
          tooltip={go}
          aria-label={go}
          onClick={() => void session.jump(text)}
        >
          <ArrowRightSmallIcon />
        </IconButton>
      }
      rightSectionPointerEvents="all"
    />
  );
}
function Results({ session }: { session: WorkbookSession }) {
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
  const cell = session.selectedCell;
  const limited =
    session.info?.unsupportedFeatures ||
    session.view!.sheet.objectCount > 0 ||
    session.viewport?.cells.some((c) => c.cell?.preservedOnly);
  const status =
    cell?.result && cell.result !== "LITERAL"
      ? cell.result
      : session.info?.calculation;
  const label =
    session.viewport?.pending || !status
      ? t["Loading"]()
      : {
          CURRENT: t["com.myoxus.workbook.current"](),
          PENDING: t["com.myoxus.workbook.pending"](),
          REQUIRES_EXCEL: t["com.myoxus.workbook.requires-excel"](),
          MISSING: t["com.myoxus.workbook.missing"](),
          UPDATED: t["com.myoxus.workbook.updated"](),
          IMPORTED: session.info?.sheets.every(
            (sheet) => !sheet.rowCount && !sheet.columnCount,
          )
            ? t["com.myoxus.workbook.saved"]()
            : t["com.myoxus.workbook.imported"](),
        }[status];
  return (
    <Badge title={limited ? t["com.myoxus.workbook.limited"]() : label}>
      {label}
      {cell?.preservedOnly
        ? " · " + t["com.myoxus.workbook.preserved"]()
        : limited
          ? " · " + t["com.myoxus.workbook.preview"]()
          : ""}
    </Badge>
  );
}
function Sheets({ session }: { session: WorkbookSession }) {
  const t = useI18n();
  return (
    <Tabs
      value={session.view!.sheet.id}
      onValueChange={(id) => session.switchSheet(id)}
    >
      <OverflowTabsList
        activeValue={session.view!.sheet.id}
        endControl={<Results session={session} />}
        items={session.info!.sheets.map((sheet) => ({
          value: sheet.id,
          label: sheet.name,
          textLabel: sheet.name,
        }))}
        moreLabel={t["com.myoxus.workbook.more-sheets"]()}
        onValueChange={(id) => session.switchSheet(id)}
      />
    </Tabs>
  );
}
