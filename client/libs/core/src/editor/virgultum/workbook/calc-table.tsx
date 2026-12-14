// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { DocsService } from "../../../modules/doc";
import { WorkbenchService } from "../../../modules/workbench";
import type { WorkbookReader } from "../../../modules/workbook/reader";
import { useService, useServiceOptional } from "@myoxus/infra";
import { useI18n } from "@myoxus/i18n";
import { FileIconXlsxIcon } from "@myoxus/icons/react";
import {
  Button,
  Center,
  Loading,
  MyoxusText,
  ReferenceCard,
  Stack,
} from "@myoxus/ui-facade";
import type { CalcTableBlockModel } from "@virgultum/core/models";
import {
  addressName,
  type Rectangle,
  type WorkbookHost,
  type WorkbookSession,
} from "@virgultum/content/workbook";
import { useMemo, useState, useSyncExternalStore } from "react";
import { useWorkbookSession } from "./index";
import { WorkbookGrid } from "./grid";
import { Results } from "./results";

export function rangeLabel(a: Rectangle) {
  const start = addressName(a);
  return a.rows === 1 && a.columns === 1
    ? start
    : start +
        ":" +
        addressName({
          row: a.row + a.rows - 1,
          column: a.column + a.columns - 1,
        });
}

/** One live reader per mounted block. A newly inserted block must reach
 * the server before it can be resolved. Never substitute unscoped reads. */
function linkedHost(reader: WorkbookReader): WorkbookHost {
  let opened = false;
  return {
    linked: true,
    watch(invalidate, signal, offline) {
      reader.watch(invalidate, signal, offline);
      // Membership changes can be silent on an otherwise idle document.
      if (signal.aborted) return;
      const timer = window.setInterval(() => {
        if (opened) invalidate();
      }, 5000);
      signal.addEventListener("abort", () => clearInterval(timer), {
        once: true,
      });
    },
    async info(signal) {
      for (let i = 0; ; i++) {
        try {
          const result = await reader.info(signal);
          opened = true;
          return result;
        } catch (error) {
          if (opened || signal.aborted || i === 3) throw error;
          await new Promise((resolve) => setTimeout(resolve, 250 * (i + 1)));
          signal.throwIfAborted();
        }
      }
    },
    range: reader.range.bind(reader),
  };
}

export default function CalcTable({
  model,
  readonly,
}: {
  model: CalcTableBlockModel;
  readonly: boolean;
}) {
  const docs = useService(DocsService);
  const { workbookId$, anchorId$, height$ } = model.props;
  const workbookId = useSyncExternalStore(
    (cb) => workbookId$.subscribe(cb),
    () => workbookId$.value,
  );
  const anchorId = useSyncExternalStore(
    (cb) => anchorId$.subscribe(cb),
    () => anchorId$.value,
  );
  const height = useSyncExternalStore(
    (cb) => height$.subscribe(cb),
    () => height$.value,
  );
  const [generation, reload] = useState(0);
  const t = useI18n();
  const host = useMemo(() => {
    if (!workbookId || !anchorId) return null;
    const reader = docs.workbookReader(model.store.id, undefined, t.language, {
      workbookId,
      anchorId,
      blockId: model.id,
    });
    return reader ? linkedHost(reader) : null;
  }, [model, workbookId, anchorId, docs, t.language]);
  const session = useWorkbookSession(host, generation);
  return (
    <div
      contentEditable={false}
      data-range-sync-exclude="true"
      tabIndex={-1}
      data-block-id={model.id}
      data-calc-table=""
    >
      {session ? (
        <RangeCard
          session={session}
          workbookId={workbookId}
          height={height}
          retry={() => reload((n) => n + 1)}
          readonly={readonly}
        />
      ) : host ? (
        <Loading />
      ) : (
        <MyoxusText>
          {t["com.myoxus.reference.target-unavailable"]()}
        </MyoxusText>
      )}
    </div>
  );
}

function RangeCard({
  session,
  workbookId,
  height,
  retry,
}: {
  session: WorkbookSession;
  workbookId: string;
  height?: number;
  readonly: boolean;
  retry: () => void;
}) {
  useSyncExternalStore(session.subscribe, session.snapshot);
  const t = useI18n();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const { info, view } = session;
  const binding = info?.calcTable;
  if (session.error || session.stale)
    return (
      <ReferenceCard
        size="small"
        title={t["com.myoxus.reference.target-unavailable"]()}
        actions={<Button onClick={retry}>{t.Retry()}</Button>}
      />
    );
  if (!binding || !view || !session.viewport)
    return (
      <Center h={96}>
        <Loading aria-label={t.Loading()} />
      </Center>
    );
  const { selection } = binding;
  const area = [selection.name, view.sheet.name + "!" + rangeLabel(selection)]
    .filter(Boolean)
    .join(" · ");
  const open = () => {
    const search = new URLSearchParams({
      sheet: view.sheet.id,
      revision: info.revisionId,
      cell: addressName(view.active),
    });
    workbench?.open(
      {
        pathname: "/" + encodeURIComponent(workbookId),
        search: search.toString(),
      },
      { at: "new-tab", show: true },
    );
  };
  return (
    <ReferenceCard
      size="preview"
      orientation="vertical"
      contained
      title={binding.title || t.Untitled()}
      icon={<FileIconXlsxIcon />}
      metadata={area}
      status={<Results session={session} />}
      actions={
        workbench && (
          <Button variant="plain" onClick={open}>
            {t["com.myoxus.calc-table.open"]()}
          </Button>
        )
      }
    >
      <Stack
        gap={0}
        h={Math.max(
          108,
          Math.min(640, height ?? Math.min(320, view.rows.length + 54)),
        )}
        miw={0}
      >
        <WorkbookGrid session={session} />
      </Stack>
    </ReferenceCard>
  );
}
