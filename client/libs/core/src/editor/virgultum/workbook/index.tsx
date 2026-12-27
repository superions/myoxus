// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  ArrowRightSmallIcon,
  BrushIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  EraserIcon,
  GridIcon,
  HeaderRowIcon,
  InsertBelowIcon,
  RedoIcon,
  RefreshCwIcon,
  SearchIcon,
  UndoIcon,
} from "@myoxus/icons/react";
import { useI18n } from "@myoxus/i18n";
import {
  Button,
  Center,
  Divider,
  Group,
  IconButton,
  Loading,
  Menu,
  MyoxusText,
  MyoxusTextInput,
  MyoxusTextarea,
  Stack,
  ToolbarRibbon,
  ToolbarRibbonGroup,
  ToolbarScrollGroup,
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
  ClipboardActions,
  EntryField,
  EditProblem,
  FormulaHelp,
  FormulaPendingActions,
  RetainedDraft,
} from "./entry";
import { FormatActions } from "./format";
import { LineItems, Sheets, StructureDialog } from "./structure";
import { SavedResult } from "./results";
import {
  ConditionalFormatMenu,
  FindReplaceBar,
  FreezePanesMenu,
  SortFilterMenu,
} from "./tools";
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
  const [structureMenuOpen, setStructureMenuOpen] = useState(false);
  const [findOpen, setFindOpen] = useState(false);
  const [replaceOpen, setReplaceOpen] = useState(false);
  // View-local gridline & header overrides per sheet; never write view chrome into XLSX.
  const [gridlinesBySheet, setGridlinesBySheet] = useState<
    Record<string, boolean>
  >({});
  const [headersBySheet, setHeadersBySheet] = useState<Record<string, boolean>>(
    {},
  );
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
  const showHeaders = headersBySheet[view.sheet.id] ?? true;
  const gridlinesLabel = showGridlines
    ? t["com.myoxus.workbook.hide-gridlines"]()
    : t["com.myoxus.workbook.show-gridlines"]();
  const headersLabel = t["com.myoxus.workbook.headers"]();
  const expandLabel = expanded
    ? t["com.myoxus.workbook.collapse"]()
    : t["com.myoxus.workbook.expand"]();
  const hasEditActions = edit.enabled && !edit.retained;
  const ribbonDisabled = edit.pending || session.stale;
  const canSum = info.language?.functions.some((f) => f.canonical === "SUM");
  const canRecalculate =
    hasEditActions &&
    !info.calcTable &&
    !session.stale &&
    !info.sheets.every((s) => !s.rowCount && !s.columnCount);
  const showFind = !info.preview && !info.calcTable;
  const showFreeze = hasEditActions && !info.calcTable;
  const hasViewRow1 = showFind || showFreeze;
  const keepFocus = (event: React.MouseEvent) => event.preventDefault();
  return (
    <Stack data-testid="workbook-editor" gap={0} flex="1 1 0" mih={0} miw={0}>
      <ToolbarRibbon
        data-myoxus-ui-role="workbook-toolbar"
        data-testid="workbook-toolbar"
      >
        <ToolbarScrollGroup>
          {hasEditActions && (
            <>
              <ToolbarRibbonGroup
                label={t["com.myoxus.workbook.group-clipboard"]()}
              >
                <Group gap={2} wrap="nowrap">
                  <IconButton
                    variant="plain"
                    tooltip={t["Undo"]()}
                    aria-label={t["Undo"]()}
                    disabled={ribbonDisabled || !info.actions.includes("UNDO")}
                    onMouseDown={keepFocus}
                    onClick={() => edit.history("UNDO")}
                  >
                    <UndoIcon />
                  </IconButton>
                  <IconButton
                    variant="plain"
                    tooltip={t["com.myoxus.workbook.redo"]()}
                    aria-label={t["com.myoxus.workbook.redo"]()}
                    disabled={ribbonDisabled || !info.actions.includes("REDO")}
                    onMouseDown={keepFocus}
                    onClick={() => edit.history("REDO")}
                  >
                    <RedoIcon />
                  </IconButton>
                  <IconButton
                    variant={edit.formatPainter ? "solid" : "plain"}
                    data-testid="workbook-format-painter"
                    aria-label={t["com.myoxus.workbook.format-painter"]()}
                    aria-pressed={Boolean(edit.formatPainter)}
                    tooltip={t["com.myoxus.workbook.format-painter"]()}
                    disabled={
                      ribbonDisabled || Boolean(edit.formatting.disabled)
                    }
                    onMouseDown={keepFocus}
                    onClick={() => {
                      if (edit.formatPainter) edit.cancelFormatPainter();
                      else edit.pickFormatPainter(false);
                    }}
                    onDoubleClick={() => edit.pickFormatPainter(true)}
                  >
                    <BrushIcon />
                  </IconButton>
                </Group>
                {edit.clipboard.enabled && (
                  <Group gap={2} wrap="nowrap">
                    <ClipboardActions
                      session={session}
                      disabled={ribbonDisabled}
                    />
                  </Group>
                )}
              </ToolbarRibbonGroup>

              <FormatActions
                session={session}
                surface="ribbon"
                disabled={ribbonDisabled}
              />

              <ToolbarRibbonGroup
                label={t["com.myoxus.workbook.group-data-cells"]()}
              >
                <Group gap={2} wrap="nowrap">
                  <ConditionalFormatMenu
                    session={session}
                    disabled={ribbonDisabled}
                  />
                  <SortFilterMenu session={session} disabled={ribbonDisabled} />
                  {canSum && (
                    <IconButton
                      variant="plain"
                      data-testid="workbook-autosum"
                      tooltip={t["com.myoxus.workbook.sum"]()}
                      aria-label={t["com.myoxus.workbook.sum"]()}
                      disabled={ribbonDisabled}
                      onMouseDown={keepFocus}
                      onClick={() => void edit.formula.sum()}
                    >
                      <span className="workbook-glyph-btn" aria-hidden="true">
                        Σ
                      </span>
                    </IconButton>
                  )}
                </Group>
                <Group gap={2} wrap="nowrap">
                  <Menu
                    contentOptions={{
                      panelWidth: "comfortable",
                      align: "start",
                    }}
                    rootOptions={{ onOpenChange: setStructureMenuOpen }}
                    items={<LineItems session={session} />}
                  >
                    <IconButton
                      variant="plain"
                      data-testid="workbook-rows-columns"
                      aria-label={t["com.myoxus.workbook.rows-columns"]()}
                      tooltip={t["com.myoxus.workbook.rows-columns"]()}
                      tooltipOptions={{
                        opened: structureMenuOpen ? false : undefined,
                      }}
                      disabled={ribbonDisabled}
                      onMouseDown={keepFocus}
                    >
                      <InsertBelowIcon />
                    </IconButton>
                  </Menu>
                  <IconButton
                    variant="plain"
                    data-testid="workbook-clear"
                    tooltip={t["com.myoxus.workbook.clear"]()}
                    aria-label={t["com.myoxus.workbook.clear"]()}
                    disabled={ribbonDisabled}
                    onMouseDown={keepFocus}
                    onClick={() => edit.clear()}
                  >
                    <EraserIcon />
                  </IconButton>
                  {canRecalculate && (
                    <IconButton
                      variant="plain"
                      data-testid="workbook-recalculate"
                      tooltip={t["com.myoxus.workbook.recalculate"]()}
                      aria-label={t["com.myoxus.workbook.recalculate"]()}
                      disabled={ribbonDisabled}
                      onMouseDown={keepFocus}
                      onClick={() => edit.recalculate()}
                    >
                      <RefreshCwIcon />
                    </IconButton>
                  )}
                </Group>
              </ToolbarRibbonGroup>
            </>
          )}

          <ToolbarRibbonGroup label={t["com.myoxus.desktop.menu.view"]()}>
            {hasViewRow1 && (
              <Group gap={2} wrap="nowrap">
                {showFind && (
                  <IconButton
                    variant={findOpen ? "soft" : "plain"}
                    data-testid="workbook-find-toggle"
                    aria-label={t["com.myoxus.find-replace.title"]()}
                    aria-pressed={findOpen}
                    tooltip={t["com.myoxus.find-replace.title"]()}
                    onMouseDown={keepFocus}
                    onClick={() =>
                      setFindOpen((open) => {
                        if (open) setReplaceOpen(false);
                        return !open;
                      })
                    }
                  >
                    <SearchIcon />
                  </IconButton>
                )}
                {showFreeze && (
                  <FreezePanesMenu
                    session={session}
                    disabled={ribbonDisabled}
                  />
                )}
              </Group>
            )}
            <Group gap={2} wrap="nowrap">
              <IconButton
                variant={showGridlines ? "soft" : "plain"}
                aria-label={gridlinesLabel}
                aria-pressed={showGridlines}
                tooltip={gridlinesLabel}
                data-testid="workbook-toggle-gridlines"
                onMouseDown={keepFocus}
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
                variant={showHeaders ? "soft" : "plain"}
                aria-label={headersLabel}
                aria-pressed={showHeaders}
                tooltip={headersLabel}
                data-testid="workbook-toggle-headers"
                onMouseDown={keepFocus}
                onClick={() =>
                  setHeadersBySheet((prev) => ({
                    ...prev,
                    [view.sheet.id]: !showHeaders,
                  }))
                }
              >
                <HeaderRowIcon />
              </IconButton>
            </Group>
          </ToolbarRibbonGroup>
        </ToolbarScrollGroup>
      </ToolbarRibbon>
      <ToolbarSurface
        justify="flex-start"
        className="workbook-formula-row"
        data-myoxus-ui-role="workbook-formula-bar"
        data-testid="workbook-formula-bar"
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
        <Divider orientation="vertical" />
        {edit.pending ? (
          <FormulaPendingActions session={session} />
        ) : (
          <span className="workbook-formula-fx" aria-hidden="true">
            fx
          </span>
        )}
        <EntryField session={session} field="formula" expanded={expanded} />
        <SavedResult session={session} />
        <IconButton
          variant="plain"
          aria-label={expandLabel}
          tooltip={expandLabel}
          aria-expanded={expanded}
          onMouseDown={keepFocus}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? <ChevronUpIcon /> : <ChevronDownIcon />}
        </IconButton>
      </ToolbarSurface>
      <FormulaHelp session={session} />
      {findOpen && (
        <FindReplaceBar
          session={session}
          showReplace={replaceOpen}
          onToggleReplace={() => setReplaceOpen((v) => !v)}
          onClose={() => {
            setFindOpen(false);
            setReplaceOpen(false);
          }}
        />
      )}
      {edit.formatPainter && (
        <MyoxusText role="status" tone="secondary" px="sm" py={2}>
          {t["com.myoxus.workbook.format-painter-hint"]()}
        </MyoxusText>
      )}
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
        showHeaders={showHeaders}
        onFindShortcut={(replace) => {
          setFindOpen(true);
          if (replace) setReplaceOpen(true);
        }}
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
