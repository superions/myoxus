// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { useState } from "react";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftSmallIcon,
  ArrowRightSmallIcon,
  DeleteIcon,
  EditIcon,
  PlusIcon,
} from "@myoxus/icons/react";
import {
  Button,
  ContextMenu,
  Divider,
  Group,
  IconButton,
  MenuItem,
  MenuSeparator,
  Modal,
  MyoxusText,
  MyoxusTextInput,
  OverflowTabsList,
  Stack,
  Tabs,
} from "@myoxus/ui-facade";
import type { SheetAxis, WorkbookSession } from "@virgultum/content/workbook";
import { Results } from "./results";

type Props = { session: WorkbookSession };
function SheetItems({ session, id }: Props & { id: string }) {
  const t = useI18n();
  const { structure: s } = session.edit;
  const { sheets, revisionId } = session.info!;
  const index = sheets.findIndex((item) => item.id === id);
  if (index < 0) return null;
  const blocked = !s.canChangeSheets;
  const last = sheets.length === 1;
  const reason = blocked
    ? t["com.myoxus.workbook.protected"]()
    : last
      ? t["com.myoxus.workbook.last-sheet"]()
      : undefined;
  const move = (to: string) =>
    s.apply(revisionId, { moveSheet: { sheetId: id, to } });
  return (
    <>
      <MenuItem
        disabled={blocked}
        prefix={<EditIcon />}
        onSelect={() => s.ask(revisionId, id, "rename")}
      >
        {t["com.myoxus.workbook.rename-sheet"]()}
      </MenuItem>
      <MenuItem
        disabled={blocked}
        prefix={<PlusIcon />}
        onSelect={() => s.ask(revisionId, id, "add")}
      >
        {t["com.myoxus.workbook.add-sheet"]()}
      </MenuItem>
      {index > 0 && (
        <MenuItem
          disabled={blocked}
          prefix={<ArrowLeftSmallIcon />}
          onSelect={() => move(sheets[index - 1].id)}
        >
          {t["com.myoxus.workbook.move-left"]()}
        </MenuItem>
      )}
      {index < sheets.length - 1 && (
        <MenuItem
          disabled={blocked}
          prefix={<ArrowRightSmallIcon />}
          onSelect={() => move(sheets[index + 1].id)}
        >
          {t["com.myoxus.workbook.move-right"]()}
        </MenuItem>
      )}
      <MenuSeparator />
      <MenuItem
        disabled={blocked || last}
        type="danger"
        prefix={<DeleteIcon />}
        onSelect={() => s.apply(revisionId, { deleteSheet: id })}
      >
        {t["com.myoxus.workbook.delete-sheet"]()}
      </MenuItem>
      {reason && (
        <MyoxusText px="sm" tone="secondary">
          {reason}
        </MyoxusText>
      )}
    </>
  );
}

export function Sheets({ session }: Props) {
  const t = useI18n();
  const { info, edit } = session;
  const active = session.view!.sheet.id;
  const [target, setTarget] = useState(active);
  const s = edit.structure;
  const revision = info!.revisionId;
  const show =
    edit.enabled && !edit.pending && !session.stale && !session.error;
  const add = t["com.myoxus.workbook.add-sheet"]();
  const plusTitle = info?.structureProtected
    ? t["com.myoxus.workbook.protected"]()
    : add;
  return (
    <ContextMenu
      asChild
      key={revision}
      disabled={!show}
      items={<SheetItems session={session} id={target} />}
    >
      <div
        className="workbook-sheet-bar"
        onContextMenu={(e) => {
          const tab = (e.target as Element).closest('[role="tab"]');
          const id =
            tab?.querySelector<HTMLElement>("[data-sheet]")?.dataset.sheet;
          if (!id) {
            e.preventDefault();
            return;
          }
          setTarget(id);
          session.switchSheet(id);
        }}
      >
        <Tabs value={active} onValueChange={(id) => session.switchSheet(id)}>
          <OverflowTabsList
            activeValue={active}
            menuPlacement="top"
            menuSideOffset={8}
            endControl={
              <Group gap="xs" wrap="nowrap">
                {show && (
                  <>
                    <IconButton
                      variant="plain"
                      tooltip={plusTitle}
                      aria-label={add}
                      aria-disabled={!s.canChangeSheets}
                      onClick={() => s.ask(revision, active, "add")}
                    >
                      <PlusIcon />
                    </IconButton>
                    <Divider orientation="vertical" />
                  </>
                )}
                <Results session={session} />
              </Group>
            }
            items={info!.sheets.map((sheet) => ({
              value: sheet.id,
              label: <span data-sheet={sheet.id}>{sheet.name}</span>,
              textLabel: sheet.name,
              menuItems: show ? (
                <SheetItems session={session} id={sheet.id} />
              ) : undefined,
              menuLabel:
                t["com.myoxus.workbook.sheet-menu"]() + " · " + sheet.name,
            }))}
            moreLabel={t["com.myoxus.workbook.more-sheets"]()}
            onReorder={
              s.canChangeSheets
                ? (order) => s.reorder(revision, order)
                : undefined
            }
            reorderInstruction={t["com.myoxus.workbook.reorder"]()}
            onValueChange={(id) => session.switchSheet(id)}
          />
        </Tabs>
      </div>
    </ContextMenu>
  );
}

export function LineItems({ session, axis }: Props & { axis?: SheetAxis }) {
  const t = useI18n();
  const s = session.edit.structure;
  const disabled = !s.canChangeLines;
  const axes: SheetAxis[] = axis ? [axis] : ["ROWS", "COLUMNS"];
  const revision = s.revision;
  return (
    <>
      {axes.map((a) => {
        const single = s.lines(a).count === 1;
        return (
          <MenuItem
            key={"add" + a}
            disabled={disabled}
            prefix={<PlusIcon />}
            suffix={
              <MyoxusText
                component="span"
                ms="md"
                tone="secondary"
                typographySlot="caption"
              >
                {s.label(a)}
              </MyoxusText>
            }
            onSelect={() => s.apply(revision, { insert: s.lines(a) })}
          >
            {a === "ROWS"
              ? single
                ? t["com.myoxus.workbook.insert-row"]()
                : t["com.myoxus.workbook.insert-rows"]()
              : single
                ? t["com.myoxus.workbook.insert-column"]()
                : t["com.myoxus.workbook.insert-columns"]()}
          </MenuItem>
        );
      })}
      <MenuSeparator />
      {axes.map((a) => {
        const single = s.lines(a).count === 1;
        return (
          <MenuItem
            key={"delete" + a}
            type="danger"
            disabled={disabled}
            prefix={<DeleteIcon />}
            suffix={
              <MyoxusText
                component="span"
                ms="md"
                tone="secondary"
                typographySlot="caption"
              >
                {s.label(a)}
              </MyoxusText>
            }
            onSelect={() => s.apply(revision, { delete: s.lines(a) })}
          >
            {a === "ROWS"
              ? single
                ? t["com.myoxus.workbook.delete-row"]()
                : t["com.myoxus.workbook.delete-rows"]()
              : single
                ? t["com.myoxus.workbook.delete-column"]()
                : t["com.myoxus.workbook.delete-columns"]()}
          </MenuItem>
        );
      })}
      {disabled && (
        <MyoxusText px="sm" tone="secondary">
          {t["com.myoxus.workbook.protected"]()}
        </MyoxusText>
      )}
    </>
  );
}

function NamePrompt({ session }: Props) {
  const t = useI18n();
  const s = session.edit.structure;
  const prompt = s.prompt!;
  const [value, setValue] = useState(prompt.name);
  const title =
    prompt.kind === "add"
      ? t["com.myoxus.workbook.add-sheet"]()
      : t["com.myoxus.workbook.rename-sheet"]();
  const invalid = !s.validName(value);
  const warn = !!value && invalid;
  return (
    <Modal
      open
      onOpenChange={(open) => {
        if (!open) s.close();
      }}
      title={title}
    >
      <Stack>
        <MyoxusTextInput
          data-autofocus
          autoSelect
          value={value}
          aria-label={t["com.myoxus.workbook.sheet-name"]()}
          placeholder={t["com.myoxus.workbook.sheet-name"]()}
          status={warn ? "error" : "default"}
          onChange={setValue}
          onEnter={() => {
            if (!invalid) s.name(value);
          }}
        />
        {warn && (
          <MyoxusText role="alert" tone="danger">
            {t["com.myoxus.workbook.invalid-sheet"]()}
          </MyoxusText>
        )}
        <Group justify="flex-end">
          <Button onClick={() => s.close()}>{t["Cancel"]()}</Button>
          <Button
            variant="primary"
            disabled={invalid}
            onClick={() => s.name(value)}
          >
            {title}
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}

export function StructureDialog({ session }: Props) {
  const t = useI18n();
  const { edit } = session;
  const s = edit.structure;
  if (s.prompt) return <NamePrompt session={session} />;
  const impact = s.impact;
  if (!impact || edit.problem !== "confirm-structure") return null;
  const change = edit.deletion!;
  const target =
    "deleteSheet" in change
      ? t["com.myoxus.workbook.delete-sheet"]() +
        " · " +
        session.info!.sheets.find((sheet) => sheet.id === change.deleteSheet)
          ?.name
      : (change.delete.axis === "ROWS"
          ? t["com.myoxus.workbook.delete-rows"]()
          : t["com.myoxus.workbook.delete-columns"]()) +
        " · " +
        s.label(change.delete.axis);
  const counts = [
    [t["com.myoxus.workbook.affected-cells"](), impact.deletedCells],
    [t["com.myoxus.workbook.affected-formulas"](), impact.formulas],
    [t["com.myoxus.workbook.affected-results"](), impact.affectedResults],
    [t["com.myoxus.workbook.affected-names"](), impact.names],
    [t["com.myoxus.workbook.affected-anchors"](), impact.deletedAnchors],
    [t["com.myoxus.workbook.broken-refs"](), impact.broken],
  ] as const;
  return (
    <Modal
      open
      title={target}
      onOpenChange={(open) => {
        if (!open) edit.cancel();
      }}
    >
      <Stack gap="sm">
        <MyoxusText>{t["com.myoxus.workbook.confirm-structure"]()}</MyoxusText>
        <MyoxusText tone="secondary">
          {t["com.myoxus.workbook.affected-sheets"]()}
        </MyoxusText>
        <MyoxusText>{impact.sheets.join(", ")}</MyoxusText>
        {counts.map(([label, count]) =>
          count > 0 ? (
            <Group key={label} justify="space-between">
              <MyoxusText>{label}</MyoxusText>
              <MyoxusText tone={label === counts[5][0] ? "danger" : "primary"}>
                {count}
              </MyoxusText>
            </Group>
          ) : null,
        )}
        {impact.references.length > 0 && (
          <>
            <MyoxusText tone="secondary">
              {t["com.myoxus.workbook.affected-refs"]()}
            </MyoxusText>
            <MyoxusText>{impact.references.join(", ")}</MyoxusText>
          </>
        )}
        <Group justify="flex-end">
          <Button data-autofocus onClick={() => edit.cancel()}>
            {t["Cancel"]()}
          </Button>
          <Button variant="destructive" onClick={() => edit.retry()}>
            {t["Delete"]()}
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}
