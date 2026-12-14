// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { DocsService } from "../../../modules/doc";
import type { WorkbookReader } from "../../../modules/workbook/reader";
import { useService } from "@myoxus/infra";
import { useI18n } from "@myoxus/i18n";
import {
  Button,
  FormSelect,
  Group,
  Loading,
  Modal,
  MyoxusText,
  Stack,
} from "@myoxus/ui-facade";
import type { BlockModel } from "@virgultum/core/store";
import {
  addressName,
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
import { rangeLabel } from "./calc-table";

type PickerProps = { model: BlockModel; close: () => void };

export default function CalcPicker({ model, close }: PickerProps) {
  const t = useI18n();
  const docs = useService(DocsService);
  const [choices, setChoices] =
    useState<Awaited<ReturnType<WorkbookReader["choices"]>>>();
  const [workbookId, choose] = useState<string>();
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
  const reader = useMemo(
    () =>
      workbookId
        ? docs.workbookReader(workbookId, undefined, t.language)
        : null,
    [docs, workbookId, t.language],
  );
  const host = useMemo(
    () =>
      reader
        ? { info: reader.info.bind(reader), range: reader.range.bind(reader) }
        : null,
    [reader],
  );
  const session = useWorkbookSession(host, retry);
  return (
    <Modal
      open
      width={workbookId ? "64rem" : "md"}
      title={t["com.myoxus.calc-table.title"]()}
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
        ) : !choices ? (
          <Loading />
        ) : choices.length ? (
          <FormSelect
            searchable
            label={t["com.myoxus.calc-table.choose"]()}
            disabled={busy}
            data={choices.map((c) => ({
              value: c.id,
              label: c.title || t.Untitled(),
            }))}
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
            {...{ model, reader, session, close, busy, setBusy }}
            retry={() => reload((n) => n + 1)}
          />
        ) : (
          <Group justify="end">
            <Button onClick={close}>{t.Cancel()}</Button>
          </Group>
        )}
      </Stack>
    </Modal>
  );
}

function RangePicker({
  session,
  reader,
  model,
  busy,
  setBusy,
  close,
  retry,
}: PickerProps & {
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
  const [error, setError] = useState(false);
  const operation = useRef<AbortController | null>(null);
  useLayoutEffect(() => {
    if (!info) return;
    setError(false);
    setRanges(undefined);
    pick(undefined);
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
  const named =
    picked &&
    picked.sheetId === view.sheet.id &&
    rangeLabel(picked) === rangeLabel(selection)
      ? picked
      : undefined;
  async function confirm() {
    if (operation.current || !view || !info || model.store.readonly) return;
    const c = new AbortController();
    operation.current = c;
    setBusy(true);
    try {
      const anchorId = await reader.bind(
        {
          pageId: model.store.id,
          revisionId: info.revisionId,
          area: { ...selection, sheetId: view.sheet.id },
          name: named?.name,
          scope: named?.scope,
          tableId: named?.tableId,
        },
        c.signal,
      );
      if (c.signal.aborted) return;
      // This is the only Page write. Re-resolve the insertion point after
      // the round trip, including concurrent edits or removal of the line.
      const store = model.store;
      if (store.readonly || store.getModelById(model.id) !== model)
        throw new Error("Missing insertion point");
      store.captureSync();
      let inserted: string | null = null;
      store.transact(() => {
        inserted = insertSiblingBlock(store, model, "myoxus:calc-table", {
          workbookId: reader.documentKey,
          anchorId,
        });
      });
      store.captureSync();
      if (!inserted) throw new Error("Missing insertion point");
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
    if (!next) return;
    session.switchSheet(next.sheetId);
    await session.jump(addressName(next));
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
          disabled={busy}
          value={view.sheet.id}
          allowDeselect={false}
          onChange={(id) => {
            pick(undefined);
            session.switchSheet(id);
          }}
        />
        {ranges.length > 0 && (
          <FormSelect
            searchable
            label={t["com.myoxus.calc-table.range"]()}
            value={named ? String(ranges.indexOf(named)) : "manual"}
            disabled={busy}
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
        <MyoxusText role="status">
          {t["com.myoxus.calc-table.range"]()} · {rangeLabel(selection)}
        </MyoxusText>
      </Group>
      <MyoxusText tone="secondary">
        {t["com.myoxus.calc-table.drag"]()}
      </MyoxusText>
      <Stack gap={0} h="min(42vh, 26rem)" miw={0} inert={busy}>
        <WorkbookGrid key={view.sheet.id} session={session} />
      </Stack>
      <MyoxusText tone="secondary">
        {t["com.myoxus.calc-table.permissions"]()}
      </MyoxusText>
      <Group justify="end">
        <Button disabled={busy} onClick={close}>
          {t.Cancel()}
        </Button>
        <Button
          variant="primary"
          loading={busy}
          disabled={busy || session.viewport?.pending}
          onClick={() => void confirm()}
        >
          {t["com.myoxus.calc-table.insert"]()}
        </Button>
      </Group>
    </>
  );
}
