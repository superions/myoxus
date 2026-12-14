// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  ArrowRightSmallIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  GridIcon,
} from "@myoxus/icons/react";
import { useI18n } from "@myoxus/i18n";
import {
  Button,
  Divider,
  IconButton,
  Center,
  Loading,
  MyoxusText,
  MyoxusTextInput,
  MyoxusTextarea,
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
import {
  EntryField,
  EditActions,
  EditProblem,
  FormulaHelp,
  RetainedDraft,
} from "./entry";
import { Sheets, StructureDialog } from "./structure";
import { SavedResult } from "./results";
import { WorkbookGrid } from "./grid";

type WorkbookObserver = {
  onInfo?: (
    info?: WorkbookInfo,
    pending?: boolean,
    settle?: () => Promise<string | undefined>,
  ) => void;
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
  const session = useWorkbookSession(host, generation, target);
  return session ? (
    <Reader
      onInfo={onInfo}
      guard={guard}
      session={session}
      retry={() => reload((n) => n + 1)}
    />
  ) : (
    <Progress />
  );
}

/** Each mounted surface owns its own selection and request lifetime. */
export function useWorkbookSession(
  host: WorkbookHost | null,
  generation = 0,
  target?: Parameters<WorkbookSession["open"]>[0],
) {
  const [mount, setMount] = useState<{
    host: WorkbookHost;
    generation: number;
    session: WorkbookSession;
  }>();
  useEffect(() => {
    if (!host) return;
    const container = new Container();
    workbookExtension(host).setup(container);
    const session = container.provider().get(WorkbookSession);
    setMount({ host, generation, session });
    void session.open(target);
    return () => session.dispose();
  }, [host, generation, target]);
  return mount?.host === host && mount.generation === generation
    ? mount.session
    : undefined;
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
  // View-local gridline override per sheet; never writes view chrome into XLSX.
  const [gridlinesBySheet, setGridlinesBySheet] = useState<
    Record<string, boolean>
  >({});
  const { info, view, edit, error } = session;
  const pending = edit.guarded;
  useLayoutEffect(() => {
    if (!pending) return;
    const controller = new AbortController();
    window.addEventListener(
      "beforeunload",
      (event) => {
        if (!edit.guarded) return;
        event.preventDefault();
        event.returnValue = true;
      },
      { signal: controller.signal },
    );
    const release = guard?.(() => {
      if (!edit.guarded) return true;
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
    if (!onInfo) return;
    const canSettle =
      info &&
      !error &&
      !session.stale &&
      !edit.retained &&
      edit.problem !== "conflict" &&
      edit.problem !== "uncertain" &&
      edit.problem !== "confirm-excel" &&
      edit.problem !== "confirm-structure";
    onInfo(
      error ? undefined : info,
      pending,
      canSettle ? () => edit.settle(info.revisionId) : undefined,
    );
    return () => onInfo();
  }, [
    info,
    error,
    onInfo,
    pending,
    edit,
    edit.problem,
    edit.retained,
    session.stale,
  ]);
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
          <RetainedDraft session={session} />
          {edit.pending && !edit.retained ? (
            <>
              {edit.draft && (
                <MyoxusTextarea
                  aria-label={t["com.myoxus.workbook.draft"]()}
                  readOnly
                  value={edit.draft.text}
                />
              )}
              <EditProblem session={session} />
              <Button disabled={edit.saving} onClick={() => edit.cancel()}>
                {t["Cancel"]()}
              </Button>
            </>
          ) : (
            <Button
              disabled={edit.saving}
              onClick={edit.retained ? () => edit.reloadConflict() : retry}
            >
              {t["Retry"]()}
            </Button>
          )}
          {info && info.sheets.length > 1 && <Sheets session={session} />}
        </Stack>
      </Center>
    );
  }
  if (!info || !view) return <Progress />;
  const showGridlines = gridlinesBySheet[view.sheet.id] ?? view.sheet.gridlines;
  const gridlinesLabel = showGridlines
    ? t["com.myoxus.workbook.hide-gridlines"]()
    : t["com.myoxus.workbook.show-gridlines"]();
  const expandLabel = expanded
    ? t["com.myoxus.workbook.collapse"]()
    : t["com.myoxus.workbook.expand"]();
  const hasEditActions = edit.enabled && !edit.retained;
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
        {hasEditActions && (
          <>
            <Divider orientation="vertical" />
            <EditActions session={session} />
          </>
        )}
        <Divider orientation="vertical" />
        <EntryField session={session} field="formula" expanded={expanded} />
        <SavedResult session={session} />
        <Divider orientation="vertical" />
        <IconButton
          variant={showGridlines ? "soft" : "plain"}
          aria-label={gridlinesLabel}
          aria-pressed={showGridlines}
          tooltip={gridlinesLabel}
          data-testid="workbook-toggle-gridlines"
          onClick={() =>
            setGridlinesBySheet((prev) => ({
              ...prev,
              [view.sheet.id]: !showGridlines,
            }))
          }
        >
          <GridIcon />
        </IconButton>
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
      {session.stale && (
        <MyoxusText role="status" tone="secondary" px="sm">
          {t["com.myoxus.workbook.stale"]()}
        </MyoxusText>
      )}
      <EditProblem session={session} />
      <RetainedDraft session={session} />
      {session.addressError && (
        <MyoxusText role="alert" tone="danger">
          {session.addressError === "stale"
            ? t["com.myoxus.workbook.target-stale"]()
            : t["com.myoxus.workbook.address-invalid"]()}
        </MyoxusText>
      )}
      <StructureDialog session={session} />
      <WorkbookGrid
        key={view.sheet.id}
        session={session}
        gridlines={showGridlines}
      />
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
      w="11ch"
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
