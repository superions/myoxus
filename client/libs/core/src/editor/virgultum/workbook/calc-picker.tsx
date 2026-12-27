// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { useGuard } from "../../../components/guard";
import { DocsService } from "../../../modules/doc";
import { OrganizeService } from "../../../modules/organize";
import { WorkbenchService } from "../../../modules/workbench";
import { WorkspaceService } from "../../../modules/workspace";
import type { WorkbookReader } from "../../../modules/workbook/reader";
import { createOperationUuid } from "../../../utils/uuid";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { useI18n } from "@myoxus/i18n";
import { FolderIcon } from "@myoxus/icons/react";
import {
  Button,
  FormSelect,
  Group,
  Loading,
  Modal,
  MyoxusText,
  MyoxusTextInput,
  Stack,
  Tabs,
  TabsList,
  TabsTrigger,
} from "@myoxus/ui-facade";
import type { CalcTableBlockModel } from "@virgultum/core/models";
import type { BlockModel } from "@virgultum/core/store";
import {
  addressName,
  parseAddress,
  type CalcSelection,
  type WorkbookSession,
} from "@virgultum/content/workbook";
import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { insertSiblingBlock } from "../doc-editor/page-slash-registry";
import { useWorkbookSession } from "./index";
import { WorkbookGrid } from "./grid";
import { rangeLabel, requestCalcTableFocus } from "./calc-state";

export type CalcRebindTarget = {
  block: CalcTableBlockModel;
  workbookId: string;
  selection?: CalcSelection;
};

type PickerProps = {
  model: BlockModel;
  close: () => void;
  rebind?: CalcRebindTarget;
};

const INITIAL_CALC_ROWS = 6;
const INITIAL_CALC_COLUMNS = 4;

function insertOrUpdateCalcBlock(
  model: BlockModel,
  workbookId: string,
  anchorId: string,
  rebind?: CalcRebindTarget,
  allowNoteFallback = false,
  focusFirstCell = false,
): string {
  const store = model.store;
  if (store.readonly) throw new Error("Page is read-only");
  if (rebind) {
    if (store.getModelById(rebind.block.id) !== rebind.block)
      throw new Error("Missing Calc Table block");
    store.captureSync();
    store.updateBlock(rebind.block, { workbookId, anchorId });
    store.captureSync();
    return rebind.block.id;
  }
  const liveAnchor =
    store.getModelById(model.id) === model
      ? model
      : allowNoteFallback
        ? (store.getBlocksByFlavour("myoxus:note")[0]?.model ?? null)
        : null;
  if (!liveAnchor) throw new Error("Missing insertion point");
  store.captureSync();
  let inserted: string | null = null;
  store.transact(() => {
    if (liveAnchor.flavour === "myoxus:note") {
      inserted = store.addBlock(
        "myoxus:calc-table",
        { workbookId, anchorId },
        liveAnchor,
      );
    } else {
      inserted = insertSiblingBlock(store, liveAnchor, "myoxus:calc-table", {
        workbookId,
        anchorId,
      });
    }
    if (inserted && focusFirstCell) requestCalcTableFocus(inserted);
  });
  store.captureSync();
  if (!inserted) throw new Error("Missing insertion point");
  return inserted;
}

/** Disambiguate duplicate workbook titles using folder paths (with short ID fallback). */
export function formatWorkbookChoices(
  choices: readonly { id: string; title: string }[],
  untitled: string,
  folderPathForDoc: (id: string) => readonly string[],
): { value: string; label: string }[] {
  const titleCounts = new Map<string, number>();
  const baseTitles = choices.map((c) => {
    const label = c.title || untitled;
    titleCounts.set(label, (titleCounts.get(label) ?? 0) + 1);
    return label;
  });

  const disambiguated = choices.map((c, idx) => {
    const base = baseTitles[idx];
    if ((titleCounts.get(base) ?? 0) <= 1)
      return { id: c.id, base, label: base };
    const path = folderPathForDoc(c.id).filter(Boolean);
    const label = path.length > 0 ? `${base} (${path.join(" / ")})` : base;
    return { id: c.id, base, label };
  });

  const labelCounts = new Map<string, number>();
  for (const item of disambiguated) {
    labelCounts.set(item.label, (labelCounts.get(item.label) ?? 0) + 1);
  }

  return disambiguated.map((item) => {
    if ((labelCounts.get(item.label) ?? 0) <= 1) {
      return { value: item.id, label: item.label };
    }
    const shortId = item.id.slice(0, 6);
    const label =
      item.label === item.base
        ? `${item.base} (${shortId})`
        : `${item.label.slice(0, -1)} · ${shortId})`;
    return { value: item.id, label };
  });
}

export default function CalcPicker({ model, close, rebind }: PickerProps) {
  const t = useI18n();
  const docs = useService(DocsService);
  const organize = useServiceOptional(OrganizeService);
  const liveFolderRows = useLiveData(organize?.folderTree.allFolderRows$);
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const canCreateDoc = useGuard("Workspace_CreateDoc");
  const canOrganize = useGuard("Workspace_Properties_Update");
  const canCreate =
    !rebind &&
    canCreateDoc &&
    !!workspace &&
    workspace.flavour !== "local" &&
    !model.store.readonly;

  const [selectedMode, setSelectedMode] = useState<"new" | "choose">("new");
  const mode = canCreate ? selectedMode : "choose";
  const [choices, setChoices] =
    useState<Awaited<ReturnType<WorkbookReader["choices"]>>>();
  const [workbookId, choose] = useState<string | undefined>(rebind?.workbookId);
  const [resumedWorkbook, setResumedWorkbook] = useState<{
    id: string;
    title: string;
  } | null>(null);
  const [error, setError] = useState(false);
  const [busy, setBusy] = useState(false);
  const [retry, reload] = useState(0);

  useEffect(() => {
    const c = new AbortController();
    const reader = docs.workbookReader(model.store.id);
    if (reader)
      void reader.choices(c.signal).then(setChoices, () => {
        if (!c.signal.aborted) setError(true);
      });
    else setError(true);
    return () => c.abort();
  }, [docs, model, retry]);

  const effectiveChoices = useMemo(() => {
    if (!choices) return choices;
    if (!resumedWorkbook) return choices;
    if (choices.some((item) => item.id === resumedWorkbook.id)) return choices;
    return [resumedWorkbook, ...choices];
  }, [choices, resumedWorkbook]);

  const choiceOptions = useMemo(() => {
    if (!effectiveChoices) return [];
    const folderNamesById = new Map<string, string>();
    for (const row of liveFolderRows ?? []) {
      if (row.type === "folder" && row.data.trim()) {
        folderNamesById.set(row.id, row.data.trim());
      }
    }
    return formatWorkbookChoices(effectiveChoices, t.Untitled(), (docId) =>
      (organize?.folderTree.folderPathForLinkedDoc(docId) ?? [])
        .map((folderId) => folderNamesById.get(folderId) ?? "")
        .filter(Boolean),
    );
  }, [effectiveChoices, liveFolderRows, organize, t]);

  const reader = useMemo(
    () =>
      mode === "choose" && workbookId
        ? docs.workbookReader(workbookId, undefined, t.language)
        : null,
    [docs, mode, workbookId, t.language],
  );
  const host = useMemo(
    () =>
      reader
        ? { info: reader.info.bind(reader), range: reader.range.bind(reader) }
        : null,
    [reader],
  );
  const session = useWorkbookSession(host, retry);
  const initialSelection =
    rebind && workbookId === rebind.workbookId ? rebind.selection : undefined;

  return (
    <Modal
      open
      width={mode === "choose" && workbookId ? "64rem" : "md"}
      title={
        rebind
          ? t["com.myoxus.calc-table.change-range"]()
          : t["com.myoxus.calc-table.title"]()
      }
      persistent={busy}
      withoutCloseButton={busy}
      onOpenChange={(open) => {
        if (!open && !busy) close();
      }}
      contentOptions={{
        "data-testid": "calc-picker",
        onKeyDown: (e) => e.stopPropagation(),
      }}
    >
      <Stack gap="sm">
        {canCreate && (
          <Tabs
            value={mode}
            onChange={(next) => {
              if (!busy && (next === "choose" || next === "new"))
                setSelectedMode(next);
            }}
          >
            <TabsList>
              <TabsTrigger value="new">
                {t["com.myoxus.calc-table.new"]()}
              </TabsTrigger>
              <TabsTrigger value="choose">
                {t["com.myoxus.calc-table.choose"]()}
              </TabsTrigger>
            </TabsList>
          </Tabs>
        )}

        {mode === "new" && canCreate ? (
          <NewCalculationPanel
            model={model}
            canOrganize={canOrganize}
            busy={busy}
            setBusy={setBusy}
            close={close}
            onResumeWithWorkbook={(id, title) => {
              setResumedWorkbook({ id, title });
              choose(id);
              setSelectedMode("choose");
            }}
            onOpenWorkbook={(id) => {
              workbench?.openDoc(id, { at: "active" });
              close();
            }}
          />
        ) : (
          <>
            {error ? (
              <Group>
                <MyoxusText role="alert">
                  {t["com.myoxus.calc-table.failed"]()}
                </MyoxusText>
                <Button
                  onClick={() => {
                    setError(false);
                    reload((n) => n + 1);
                  }}
                >
                  {t.Retry()}
                </Button>
              </Group>
            ) : !effectiveChoices ? (
              <Loading />
            ) : effectiveChoices.length ? (
              <FormSelect
                searchable
                label={t["com.myoxus.calc-table.choose"]()}
                placeholder={t["com.myoxus.calc-table.choose"]()}
                disabled={busy}
                data={choiceOptions}
                value={workbookId ?? null}
                allowDeselect={false}
                onChange={choose}
              />
            ) : (
              <MyoxusText>{t["com.myoxus.calc-table.empty"]()}</MyoxusText>
            )}
            {session && reader && workbookId ? (
              <RangePicker
                key={workbookId}
                model={model}
                rebind={rebind}
                initialSelection={initialSelection}
                allowNoteFallback={resumedWorkbook?.id === workbookId}
                reader={reader}
                session={session}
                close={close}
                busy={busy}
                setBusy={setBusy}
                retry={() => reload((n) => n + 1)}
              />
            ) : (
              <Group justify="end">
                <Button onClick={close}>{t.Cancel()}</Button>
              </Group>
            )}
          </>
        )}
      </Stack>
    </Modal>
  );
}

function NewCalculationPanel({
  model,
  canOrganize,
  busy,
  setBusy,
  close,
  onResumeWithWorkbook,
  onOpenWorkbook,
}: {
  model: BlockModel;
  canOrganize: boolean;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  close: () => void;
  onResumeWithWorkbook: (id: string, title: string) => void;
  onOpenWorkbook: (id: string) => void;
}) {
  const t = useI18n();
  const docs = useService(DocsService);
  const organize = useServiceOptional(OrganizeService);
  const pageId = model.store.id;
  const folderPathNames$ = useMemo(
    () => organize?.folderTree.folderPathNamesForLinkedDoc$(pageId),
    [organize, pageId],
  );
  const folderPathNames = useLiveData(folderPathNames$) ?? [];
  const folderIds = useMemo(
    () => organize?.folderTree.folderPathForLinkedDoc(pageId) ?? [],
    [organize, pageId, folderPathNames],
  );
  const targetFolderId = canOrganize ? folderIds.at(-1) : undefined;
  const destinationLabel =
    targetFolderId && folderPathNames.length > 0
      ? folderPathNames.join(" / ")
      : t["com.myoxus.calc-table.workspace-root"]();

  const [title, setTitle] = useState(() => t["com.myoxus.calc-table.new"]());
  const [created, setCreated] = useState<{ id: string; title: string } | null>(
    null,
  );
  const [failure, setFailure] = useState<"create" | "insert" | null>(null);
  // Keep one idempotent creation key across retries once a create request has been sent.
  const receiptRef = useRef<{
    key: string;
    operationId: string;
    sent: boolean;
  } | null>(null);
  const opRef = useRef<AbortController | null>(null);

  useEffect(() => {
    return () => {
      opRef.current?.abort();
      opRef.current = null;
    };
  }, []);

  const sanitizedTitle = title
    .replace(/[/\\]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  const effectiveTitle = sanitizedTitle || t["com.myoxus.calc-table.new"]();
  const lockedInput = busy || !!created || !!receiptRef.current?.sent;

  async function bindAndInsert(
    workbookId: string,
    signal: AbortSignal,
    allowNoteFallback: boolean,
  ) {
    const newReader = docs.workbookReader(workbookId, undefined, t.language);
    if (!newReader) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    const info = await newReader.info(signal);
    const sheet = info.sheets.find((s) => s.visibility === "VISIBLE");
    if (!sheet) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
    const anchorId = await newReader.bind(
      {
        pageId,
        revisionId: info.revisionId,
        area: {
          sheetId: sheet.id,
          row: 0,
          column: 0,
          rows: INITIAL_CALC_ROWS,
          columns: INITIAL_CALC_COLUMNS,
        },
      },
      signal,
    );
    if (signal.aborted) return;
    insertOrUpdateCalcBlock(
      model,
      workbookId,
      anchorId,
      undefined,
      allowNoteFallback,
      true,
    );
    close();
  }

  async function confirmCreate() {
    if (busy || opRef.current || model.store.readonly) return;
    const controller = new AbortController();
    opRef.current = controller;
    setBusy(true);
    setFailure(null);
    try {
      let workbookId = created?.id;
      let committedTitle = created?.title ?? effectiveTitle;
      if (!workbookId) {
        const key = JSON.stringify([
          pageId,
          targetFolderId ?? null,
          effectiveTitle,
        ]);
        const operationId =
          receiptRef.current?.key === key
            ? receiptRef.current.operationId
            : createOperationUuid();
        receiptRef.current = { key, operationId, sent: true };
        workbookId = await docs.createWorkbook(
          operationId,
          effectiveTitle,
          targetFolderId,
        );
        committedTitle = effectiveTitle;
        if (controller.signal.aborted) return;
        setCreated({ id: workbookId, title: committedTitle });
      }
      try {
        await bindAndInsert(workbookId, controller.signal, !!created);
      } catch {
        if (!controller.signal.aborted) setFailure("insert");
      }
    } catch {
      if (!controller.signal.aborted) setFailure("create");
    } finally {
      if (!controller.signal.aborted) setBusy(false);
      opRef.current = null;
    }
  }

  return (
    <Stack gap="sm">
      <MyoxusTextInput
        data-autofocus
        autoSelect
        label={t.Title()}
        value={title}
        disabled={lockedInput}
        maxLength={120}
        onChange={setTitle}
        onEnter={() => void confirmCreate()}
      />
      <Group gap="xs" wrap="nowrap">
        <FolderIcon />
        <MyoxusText tone="secondary" typographySlot="body-small">
          {t["com.myoxus.m.selector.where-folder"]()}: {destinationLabel}
        </MyoxusText>
      </Group>
      <MyoxusText tone="secondary">
        {t["com.myoxus.calc-table.permissions"]()}
      </MyoxusText>
      {failure === "create" && (
        <MyoxusText role="alert" tone="danger">
          {t["com.myoxus.workbook.create-error"]()}
        </MyoxusText>
      )}
      {failure === "insert" && created && (
        <Stack gap="xs" role="alert">
          <MyoxusText tone="danger">
            {t["com.myoxus.calc-table.created-failed"]()}
          </MyoxusText>
          <Group justify="end">
            <Button disabled={busy} onClick={() => onOpenWorkbook(created.id)}>
              {t["com.myoxus.calc-table.open"]()}
            </Button>
            <Button
              variant="primary"
              disabled={busy}
              onClick={() => onResumeWithWorkbook(created.id, created.title)}
            >
              {t["com.myoxus.calc-table.resume"]()}
            </Button>
          </Group>
        </Stack>
      )}
      {!(failure === "insert" && created) && (
        <Group justify="end">
          <Button disabled={busy} onClick={close}>
            {t.Cancel()}
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={busy || model.store.readonly}
            onClick={() => void confirmCreate()}
          >
            {failure === "create" ? t.Retry() : t.Create()}
          </Button>
        </Group>
      )}
    </Stack>
  );
}

function parseRangeInput(
  raw: string,
  sheets: readonly { id: string; name: string }[],
  currentSheetId: string,
): {
  sheetId: string;
  row: number;
  column: number;
  rows: number;
  columns: number;
} | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  let sheetId = currentSheetId;
  let refPart = trimmed;
  const bang = trimmed.lastIndexOf("!");
  if (bang >= 0) {
    let sheetPart = trimmed.slice(0, bang).trim();
    if (
      sheetPart.length >= 2 &&
      sheetPart.startsWith("'") &&
      sheetPart.endsWith("'")
    ) {
      sheetPart = sheetPart.slice(1, -1).replace(/''/g, "'");
    }
    const matched = sheets.find(
      (s) => s.name.toLowerCase() === sheetPart.toLowerCase(),
    );
    if (!matched) return null;
    sheetId = matched.id;
    refPart = trimmed.slice(bang + 1).trim();
  }
  const parts = refPart.split(":");
  if (parts.length > 2) return null;
  const a = parseAddress(parts[0]);
  const b = parts.length === 2 ? parseAddress(parts[1]) : a;
  if (!a || !b) return null;
  const row = Math.min(a.row, b.row);
  const column = Math.min(a.column, b.column);
  const rows = Math.abs(b.row - a.row) + 1;
  const columns = Math.abs(b.column - a.column) + 1;
  if (rows * columns > 16384) return null;
  return { sheetId, row, column, rows, columns };
}

function RangePicker({
  session,
  reader,
  model,
  rebind,
  initialSelection,
  allowNoteFallback = false,
  busy,
  setBusy,
  close,
  retry,
}: PickerProps & {
  initialSelection?: CalcSelection;
  allowNoteFallback?: boolean;
  reader: WorkbookReader;
  session: WorkbookSession;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  retry: () => void;
}) {
  useSyncExternalStore(session.subscribe, session.snapshot);
  const t = useI18n();
  const { view, info } = session;
  const [ranges, setRanges] = useState<readonly CalcSelection[]>();
  const [picked, pick] = useState<CalcSelection>();
  const [locating, setLocating] = useState(false);
  const [error, setError] = useState(false);
  const [rangeDraft, setRangeDraft] = useState<string | null>(null);
  const [rangeError, setRangeError] = useState(false);
  const operation = useRef<AbortController | null>(null);
  const appliedInitial = useRef(false);

  useLayoutEffect(() => {
    if (!info) return;
    setError(false);
    setRanges(undefined);
    pick(undefined);
    setRangeDraft(null);
    setRangeError(false);
    appliedInitial.current = false;
    const c = new AbortController();
    void reader.ranges(info.revisionId, c.signal).then(setRanges, () => {
      if (!c.signal.aborted) setError(true);
    });
    return () => {
      c.abort();
      operation.current?.abort();
      operation.current = null;
    };
  }, [reader, info]);

  useEffect(() => {
    if (!initialSelection || !info || !ranges || appliedInitial.current) return;
    appliedInitial.current = true;
    const targetSheet = info.sheets.find(
      (s) => s.id === initialSelection.sheetId,
    );
    if (!targetSheet) return;
    const matched = ranges.find(
      (r) =>
        r.sheetId === initialSelection.sheetId &&
        r.name === initialSelection.name &&
        r.scope === initialSelection.scope &&
        r.tableId === initialSelection.tableId,
    );
    void (async () => {
      session.switchSheet(targetSheet.id);
      setLocating(true);
      await session.jump(addressName(initialSelection));
      setLocating(false);
      if (session.view?.sheet.id !== targetSheet.id || session.addressError)
        return;
      session.selectRange(initialSelection);
      if (matched) pick(matched);
    })();
  }, [initialSelection, info, ranges, session]);

  if (session.error || error)
    return (
      <Group justify="end">
        <MyoxusText role="alert">
          {t["com.myoxus.calc-table.failed"]()}
        </MyoxusText>
        <Button onClick={close}>{t.Cancel()}</Button>
        <Button onClick={retry}>{t.Retry()}</Button>
      </Group>
    );
  if (!view || !info || !ranges) return <Loading />;
  const selection = session.selection;
  const currentRangeLabel = rangeLabel(selection);
  const liveParsed =
    rangeDraft !== null
      ? parseRangeInput(rangeDraft, info.sheets, view.sheet.id)
      : null;
  const statusSheetName = liveParsed
    ? (info.sheets.find((s) => s.id === liveParsed.sheetId)?.name ??
      view.sheet.name)
    : view.sheet.name;
  const statusRangeLabel = liveParsed
    ? rangeLabel(liveParsed)
    : currentRangeLabel;
  const named =
    picked &&
    picked.sheetId === view.sheet.id &&
    rangeLabel(picked) === currentRangeLabel
      ? picked
      : undefined;

  async function applyRangeDraft(raw: string): Promise<boolean> {
    if (!view || !info) return false;
    const parsed = parseRangeInput(raw, info.sheets, view.sheet.id);
    if (!parsed) {
      setRangeError(true);
      return false;
    }
    setRangeError(false);
    setRangeDraft(null);
    pick(undefined);
    if (parsed.sheetId !== view.sheet.id) {
      session.switchSheet(parsed.sheetId);
    }
    setLocating(true);
    const endAddress = addressName({
      row: parsed.row + parsed.rows - 1,
      column: parsed.column + parsed.columns - 1,
    });
    const startAddress = addressName({
      row: parsed.row,
      column: parsed.column,
    });
    if (endAddress !== startAddress) await session.jump(endAddress);
    await session.jump(startAddress);
    setLocating(false);
    if (session.view?.sheet.id !== parsed.sheetId || session.addressError) {
      setRangeError(true);
      return false;
    }
    session.selectRange(parsed);
    return true;
  }

  async function confirm() {
    if (locating || operation.current || !view || !info || model.store.readonly)
      return;
    let area = { ...selection, sheetId: view.sheet.id };
    let bindNamed = named;
    if (rangeDraft !== null && rangeDraft.trim() !== currentRangeLabel) {
      const parsed = parseRangeInput(rangeDraft, info.sheets, view.sheet.id);
      if (!parsed) {
        setRangeError(true);
        return;
      }
      setRangeError(false);
      setRangeDraft(null);
      area = parsed;
      bindNamed = undefined;
    }
    const c = new AbortController();
    operation.current = c;
    setBusy(true);
    try {
      const anchorId = await reader.bind(
        {
          pageId: model.store.id,
          revisionId: info.revisionId,
          area,
          name: bindNamed?.name,
          scope: bindNamed?.scope,
          tableId: bindNamed?.tableId,
        },
        c.signal,
      );
      if (c.signal.aborted) return;
      // This is the only Page write. Re-resolve the insertion point after
      // the round trip, including concurrent edits or removal of the line.
      insertOrUpdateCalcBlock(
        model,
        reader.documentKey,
        anchorId,
        rebind,
        allowNoteFallback,
      );
      close();
    } catch {
      if (!c.signal.aborted) setError(true);
    } finally {
      if (!c.signal.aborted) setBusy(false);
      operation.current = null;
    }
  }

  const onRange = async (value: string) => {
    const next = ranges[Number(value)];
    pick(undefined);
    setRangeDraft(null);
    setRangeError(false);
    if (!next) return;
    session.switchSheet(next.sheetId);
    setLocating(true);
    await session.jump(addressName(next));
    setLocating(false);
    if (session.view?.sheet.id !== next.sheetId || session.addressError) return;
    session.selectRange(next);
    pick(next);
  };

  return (
    <>
      <Group grow align="end">
        <FormSelect
          label={t["com.myoxus.calc-table.sheet"]()}
          data={info.sheets.map((s) => ({ value: s.id, label: s.name }))}
          disabled={busy || locating}
          value={view.sheet.id}
          allowDeselect={false}
          onChange={(id) => {
            pick(undefined);
            setRangeDraft(null);
            setRangeError(false);
            session.switchSheet(id);
          }}
        />
        {ranges.length > 0 && (
          <FormSelect
            searchable
            label={t["com.myoxus.calc-table.range"]()}
            value={named ? String(ranges.indexOf(named)) : "manual"}
            disabled={busy || locating}
            data={[
              { value: "manual", label: t["com.myoxus.calc-table.drag"]() },
              ...ranges.map((r, i) => ({
                value: String(i),
                label:
                  r.name +
                  " · " +
                  info.sheets.find((s) => s.id === r.sheetId)?.name +
                  "!" +
                  rangeLabel(r),
              })),
            ]}
            allowDeselect={false}
            onChange={(v) => void onRange(v)}
          />
        )}
        <MyoxusTextInput
          mono
          label={
            ranges.length > 0
              ? t["com.myoxus.workbook.address"]()
              : t["com.myoxus.calc-table.range"]()
          }
          placeholder="A1:D6"
          disabled={busy || locating}
          value={rangeDraft ?? currentRangeLabel}
          status={rangeError ? "error" : "default"}
          data-testid="calc-picker-range-input"
          onFocus={() => setRangeDraft(currentRangeLabel)}
          onChange={(next) => {
            setRangeDraft(next);
            setRangeError(false);
          }}
          onBlur={(event) => {
            if (
              event.relatedTarget instanceof HTMLElement &&
              event.relatedTarget.dataset.testid === "calc-picker-confirm"
            ) {
              return;
            }
            if (rangeDraft === null) return;
            if (rangeDraft.trim() === currentRangeLabel) {
              setRangeDraft(null);
              setRangeError(false);
              return;
            }
            void applyRangeDraft(rangeDraft);
          }}
          onEnter={(val) => {
            void applyRangeDraft(val);
          }}
        />
      </Group>
      <Group justify="space-between" wrap="nowrap">
        <MyoxusText tone="secondary" typographySlot="body-small">
          {t["com.myoxus.calc-table.drag"]()}
        </MyoxusText>
        <MyoxusText role="status" typographySlot="body-small">
          {statusSheetName}!{statusRangeLabel}
        </MyoxusText>
      </Group>
      <Stack
        className="calc-picker-grid"
        gap={0}
        h="min(42vh, 26rem)"
        miw={0}
        inert={busy || locating}
      >
        <WorkbookGrid key={view.sheet.id} session={session} />
      </Stack>
      <MyoxusText tone="secondary">
        {t["com.myoxus.calc-table.permissions"]()}
      </MyoxusText>
      <Group justify="end">
        <Button
          disabled={busy}
          onMouseDown={(event) => event.preventDefault()}
          onClick={close}
        >
          {t.Cancel()}
        </Button>
        <Button
          variant="primary"
          data-testid="calc-picker-confirm"
          loading={busy}
          disabled={busy || locating || session.viewport?.pending}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => void confirm()}
        >
          {rebind ? t.Save() : t["com.myoxus.calc-table.insert"]()}
        </Button>
      </Group>
    </>
  );
}
