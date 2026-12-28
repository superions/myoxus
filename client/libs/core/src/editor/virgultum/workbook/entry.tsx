// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import {
  CheckIcon,
  CopyIcon,
  PasteIcon,
  CloseIcon,
  EraserIcon,
  MoreHorizontalIcon,
  RedoIcon,
  UndoIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Badge,
  CommandCombobox,
  Divider,
  useCommandCombobox,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MenuSeparator,
  MyoxusText,
  MyoxusTextarea,
} from "@myoxus/ui-facade";
import { addressName, type WorkbookSession } from "@virgultum/content/workbook";
import { type RefObject, useLayoutEffect, useRef, useState } from "react";
import { FormatActions } from "./format";
import { readCells, writeCells } from "./clipboard";

type Props = { session: WorkbookSession };

/** Both textareas render the same draft. On a field handoff the previous
 * selection wins over the pointer position of the receiving field. */
export function EntryField({
  session,
  field,
  expanded = false,
  initialKeyGuardRef,
}: Props & {
  field: "formula" | "cell";
  expanded?: boolean;
  initialKeyGuardRef?: RefObject<string | null>;
}) {
  const t = useI18n();
  const ref = useRef<HTMLTextAreaElement>(null);
  const { edit, info, detail, selectedCell } = session;
  const { draft } = edit;
  const inline = field === "cell";
  // Scrolling can unmount the virtualized cell. Continue typing in the
  // formula field at the same caret without changing the scroll anchor.
  const at = session.view!.active;
  const fallback =
    !inline &&
    draft?.field === "cell" &&
    !session.viewport?.cells.some(
      (c) => c.row === at.row && c.column === at.column,
    );
  const active = draft?.field === field || fallback;
  const focusVersion = edit.formula.focusVersion;
  const refocus = edit.problem === "invalid" || edit.problem === "blocked";
  const handover = () => {
    if (!draft || draft.composing || !ref.current) return;
    draft.field = field;
    ref.current.focus({ preventScroll: true });
    ref.current.setSelectionRange(draft.start, draft.end);
  };
  useLayoutEffect(() => {
    if (!inline || !initialKeyGuardRef || !active) return;
    const node = ref.current;
    if (!node) return;
    const onBeforeInput = (event: InputEvent) => {
      const expected = initialKeyGuardRef.current;
      if (expected === null) return;
      if (
        !event.isComposing &&
        event.inputType === "insertText" &&
        event.data === expected
      ) {
        if (event.cancelable) {
          initialKeyGuardRef.current = null;
          event.preventDefault();
        }
        return;
      }
      initialKeyGuardRef.current = null;
    };
    node.addEventListener("beforeinput", onBeforeInput);
    return () => {
      // Do not clear initialKeyGuardRef here: React StrictMode runs setup ->
      // cleanup -> setup synchronously on mount before beforeinput arrives.
      node.removeEventListener("beforeinput", onBeforeInput);
    };
  }, [inline, active, initialKeyGuardRef]);
  useLayoutEffect(() => {
    if (active && draft && ref.current) {
      if (fallback) draft.field = "formula";
      ref.current.focus({ preventScroll: true });
      ref.current.setSelectionRange(draft.start, draft.end);
    }
  }, [active, draft, fallback, refocus, focusVersion]);
  const value = detail?.hidden
    ? t["com.myoxus.workbook.formula-hidden"]()
    : edit.enabled
      ? edit.source
      : detail?.formula
        ? "=" + detail.formula.replace(/^=/, "")
        : (selectedCell?.display ?? "");
  const readonly =
    (!draft && !edit.available) ||
    edit.locked ||
    (!draft &&
      ((!!selectedCell?.hasFormula && !detail) || session.viewport?.pending));
  const displayValue = draft?.text ?? value;
  const inlineRows = inline ? Math.max(1, displayValue.split("\n").length) : 1;
  return (
    <MyoxusTextarea
      ref={ref}
      presentation={inline ? "cell" : undefined}
      data-testid={"workbook-" + field}
      aria-label={
        inline
          ? addressName(session.view!.active)
          : info?.preview
            ? t["com.myoxus.workbook.preview-value"]()
            : t["com.myoxus.workbook.formula"]()
      }
      value={displayValue}
      wrap={expanded ? "soft" : "off"}
      rows={expanded ? 5 : inlineRows}
      inputStyle={
        inline
          ? {
              display: "block",
              lineHeight: "normal",
              paddingInline: "0.25rem",
              overflow: "hidden",
            }
          : undefined
      }
      flex={inline ? undefined : "1 1 0"}
      miw={0}
      autoComplete="off"
      spellCheck={false}
      readOnly={readonly}
      aria-invalid={edit.problem === "invalid"}
      onMouseDown={(event) => {
        if (inline && initialKeyGuardRef) initialKeyGuardRef.current = null;
        event.stopPropagation();
        if (draft && draft.field !== field) {
          event.preventDefault();
          handover();
        }
      }}
      onFocus={() => {
        if (draft && draft.field !== field) handover();
      }}
      onBlur={() => {
        if (inline && initialKeyGuardRef) initialKeyGuardRef.current = null;
      }}
      onClick={(event) => {
        if (!readonly && !draft) {
          const { selectionStart, selectionEnd } = event.currentTarget;
          edit.begin(field);
          edit.formula.caret(selectionStart, selectionEnd);
        }
      }}
      onSelect={(event) => {
        if (draft?.field === field) {
          edit.formula.caret(
            event.currentTarget.selectionStart,
            event.currentTarget.selectionEnd,
          );
        }
      }}
      onChange={(text) => {
        if (
          inline &&
          initialKeyGuardRef &&
          initialKeyGuardRef.current !== null
        ) {
          const expected = initialKeyGuardRef.current;
          initialKeyGuardRef.current = null;
          if (
            draft &&
            !draft.composing &&
            draft.text === expected &&
            text === expected + expected
          ) {
            if (ref.current) {
              ref.current.value = draft.text;
              ref.current.setSelectionRange(
                draft.text.length,
                draft.text.length,
              );
            }
            return;
          }
        }
        const node = ref.current;
        const start = node?.selectionStart ?? text.length;
        const end = node?.selectionEnd ?? start;
        if (!draft) {
          edit.begin(field, text);
          edit.formula.caret(start, end);
        } else {
          edit.change(text, start, end);
        }
      }}
      onCompositionStart={() => {
        if (inline && initialKeyGuardRef) initialKeyGuardRef.current = null;
        if (!draft) edit.begin(field);
        if (edit.draft) edit.draft.composing = true;
      }}
      onCompositionEnd={() => {
        if (edit.draft) {
          edit.draft.composing = false;
          edit.formula.update();
        }
      }}
      onKeyDown={(event) => {
        if (inline && initialKeyGuardRef) initialKeyGuardRef.current = null;
        if (!draft && event.key === "Escape") return;
        event.stopPropagation();
        if (
          event.nativeEvent.isComposing ||
          draft?.composing ||
          event.keyCode === 229
        )
          return;
        if (!draft) return;
        if (edit.formula.key(event.key)) {
          event.preventDefault();
          return;
        }
        if (event.key === "Escape") {
          event.preventDefault();
          edit.cancel();
        } else if (
          event.key === "Tab" ||
          (event.key === "Enter" && !event.altKey && !event.shiftKey)
        ) {
          event.preventDefault();
          edit.commit(event.key === "Enter" ? "down" : "across");
        }
      }}
    />
  );
}

export function FormulaPendingActions({ session }: Props) {
  const { edit } = session;
  const t = useI18n();
  if (!edit.enabled || edit.retained || !edit.pending) return null;
  const confirm = t["Confirm"]();
  const cancel = t["Cancel"]();
  return (
    <>
      <IconButton
        variant="plain"
        tooltip={cancel}
        aria-label={cancel}
        disabled={edit.saving}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => edit.cancel()}
      >
        <CloseIcon />
      </IconButton>
      <IconButton
        variant="plain"
        tooltip={confirm}
        aria-label={confirm}
        disabled={
          !edit.draft ||
          edit.locked ||
          edit.problem === "conflict" ||
          edit.problem === "confirm-excel"
        }
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => edit.commit()}
      >
        <CheckIcon />
      </IconButton>
    </>
  );
}

export function EditActions({ session }: Props) {
  const { edit, info } = session;
  const t = useI18n();
  if (!edit.enabled || edit.retained) return null;
  const confirm = t["Confirm"]();
  const cancel = t["Cancel"]();
  if (edit.pending)
    return (
      <>
        <IconButton
          variant="plain"
          tooltip={cancel}
          aria-label={cancel}
          disabled={edit.saving}
          onClick={() => edit.cancel()}
        >
          <CloseIcon />
        </IconButton>
        <IconButton
          variant="plain"
          tooltip={confirm}
          aria-label={confirm}
          disabled={
            !edit.draft ||
            edit.locked ||
            edit.problem === "conflict" ||
            edit.problem === "confirm-excel"
          }
          onClick={() => edit.commit()}
        >
          <CheckIcon />
        </IconButton>
      </>
    );
  const sum = t["com.myoxus.workbook.sum"]();
  const narrow = session.viewportWidth < 700;
  const canSum = info?.language?.functions.some((f) => f.canonical === "SUM");
  const more = t["com.myoxus.common.more-actions"]();
  const undo = t["Undo"](),
    redo = t["com.myoxus.workbook.redo"](),
    clear = t["com.myoxus.workbook.clear"]();
  return (
    <>
      {narrow ? (
        <Menu
          items={
            <>
              {edit.clipboard.enabled && (
                <>
                  <MenuItem
                    prefix={<CopyIcon />}
                    disabled={edit.clipboard.busy}
                    onSelect={() => void edit.clipboard.copy(writeCells)}
                  >
                    {t["Copy"]()}
                  </MenuItem>
                  <MenuItem
                    prefix={<PasteIcon />}
                    disabled={edit.clipboard.busy}
                    onSelect={() => void edit.clipboard.paste(readCells)}
                  >
                    {t["com.myoxus.context-menu.paste"]()}
                  </MenuItem>
                  <MenuItem
                    prefix={<PasteIcon />}
                    disabled={edit.clipboard.busy}
                    onSelect={() => void edit.clipboard.paste(readCells, true)}
                  >
                    {t["com.myoxus.workbook.paste-values"]()}
                  </MenuItem>
                  <MenuSeparator />
                </>
              )}
              {canSum && (
                <MenuItem onSelect={() => void edit.formula.sum()}>
                  {sum}
                </MenuItem>
              )}
              <MenuItem prefix={<EraserIcon />} onSelect={() => edit.clear()}>
                {clear}
              </MenuItem>
            </>
          }
        >
          <IconButton aria-label={more} tooltip={more}>
            <MoreHorizontalIcon />
          </IconButton>
        </Menu>
      ) : (
        edit.clipboard.enabled && <ClipboardActions session={session} />
      )}
      {!narrow && canSum && (
        <Button variant="plain" onClick={() => void edit.formula.sum()}>
          {sum}
        </Button>
      )}
      {!narrow && (edit.clipboard.enabled || canSum) && (
        <Divider orientation="vertical" />
      )}
      <IconButton
        variant="plain"
        tooltip={undo}
        aria-label={undo}
        disabled={!info!.actions.includes("UNDO")}
        onClick={() => edit.history("UNDO")}
      >
        <UndoIcon />
      </IconButton>
      <IconButton
        variant="plain"
        tooltip={redo}
        aria-label={redo}
        disabled={!info!.actions.includes("REDO")}
        onClick={() => edit.history("REDO")}
      >
        <RedoIcon />
      </IconButton>
      {!narrow && (
        <IconButton
          variant="plain"
          tooltip={clear}
          aria-label={clear}
          onClick={() => edit.clear()}
        >
          <EraserIcon />
        </IconButton>
      )}
      <Divider orientation="vertical" />
      <FormatActions session={session} />
    </>
  );
}
export function ClipboardActions({
  session: { edit },
  disabled = false,
}: Props & { disabled?: boolean }) {
  const t = useI18n();
  const [opened, setOpened] = useState(false);
  const copy = t["Copy"](),
    paste = t["com.myoxus.context-menu.paste"]();
  const { clipboard } = edit;
  const blocked = disabled || clipboard.busy;
  const keepFocus = (event: React.MouseEvent) => event.preventDefault();
  return (
    <>
      <IconButton
        variant="plain"
        tooltip={copy}
        aria-label={copy}
        disabled={blocked}
        onMouseDown={keepFocus}
        onClick={() => void clipboard.copy(writeCells)}
      >
        <CopyIcon />
      </IconButton>
      <Menu
        rootOptions={{ onOpenChange: setOpened }}
        items={
          <>
            <MenuItem
              disabled={blocked}
              onSelect={() => void clipboard.paste(readCells)}
            >
              {paste}
            </MenuItem>
            <MenuItem
              disabled={blocked}
              onSelect={() => void clipboard.paste(readCells, true)}
            >
              {t["com.myoxus.workbook.paste-values"]()}
            </MenuItem>
          </>
        }
      >
        <IconButton
          variant="plain"
          aria-label={paste}
          tooltip={paste}
          tooltipOptions={{ opened: opened ? false : undefined }}
          disabled={blocked}
          onMouseDown={keepFocus}
        >
          <PasteIcon />
        </IconButton>
      </Menu>
    </>
  );
}
/** The confirmed value remains in the formula bar. Local text is kept
 * separate and copyable until a freshly selected target is confirmed. */
export function RetainedDraft({ session: { edit } }: Props) {
  const t = useI18n();
  const data = edit.retained;
  if (!data) return null;
  const target = edit.chosen;
  return (
    <Group
      gap="xs"
      p="xs"
      role="group"
      aria-label={t["com.myoxus.workbook.draft"]()}
    >
      <Badge>
        {t["com.myoxus.workbook.draft"]()} · {data.sheet}!
        {addressName(data.draft.origin)}
      </Badge>
      <MyoxusTextarea
        readOnly
        aria-label={t["com.myoxus.workbook.draft"]()}
        value={data.draft.text}
        rows={1}
        flex="1 1 12rem"
        miw={0}
      />
      {!target && (
        <MyoxusText typographySlot="body-small">
          {edit.canReapply
            ? t["com.myoxus.workbook.reselect"]()
            : t["com.myoxus.workbook.no-edit"]()}
        </MyoxusText>
      )}
      <Button disabled={!target} onClick={() => edit.reapply()}>
        {t["com.myoxus.workbook.reapply"]()}
        {target ? " · " + addressName(target) : ""}
      </Button>
      <Button
        variant="plain"
        disabled={edit.saving}
        onClick={() => edit.cancel()}
      >
        {t["com.myoxus.workbook.discard"]()}
      </Button>
    </Group>
  );
}
export function EditProblem({ session }: Props) {
  const { edit } = session;
  const t = useI18n();
  if (!edit.problem || edit.problem === "confirm-structure") return null;
  const message = t[`com.myoxus.workbook.${edit.problem}`]();
  return (
    <Group gap="xs" px="sm" role="alert">
      <MyoxusText tone={edit.problem === "finish" ? "secondary" : "danger"}>
        {message}
      </MyoxusText>
      {edit.problem === "conflict" && (
        <Button disabled={edit.saving} onClick={() => edit.reloadConflict()}>
          {t["com.myoxus.editor.toolbar.reload"]()}
        </Button>
      )}
      {edit.problem === "uncertain" || edit.problem === "confirm-excel" ? (
        <Button onClick={() => edit.retry()}>
          {edit.problem === "uncertain" ? t["Retry"]() : t["Confirm"]()}
        </Button>
      ) : null}
      {(!edit.pending || (!edit.draft && !edit.saving)) && (
        <Button onClick={() => edit.cancel()}>{t["Cancel"]()}</Button>
      )}
    </Group>
  );
}

/** Keep suggestions out of the grid's hit area. Retain the textarea caret
 * on mouse selection and render the current argument as text as well. */
export function FormulaHelp({ session }: Props) {
  const t = useI18n();
  const { formula, draft } = session.edit;
  // Controlled strictly by formula.suggestions; do not dismiss on click-outside
  // because the formula input itself lives outside DropdownTarget.
  const store = useCommandCombobox({
    opened: formula.suggestions.length > 0,
  });
  if (!draft || !formula.active) return null;
  const { hint, help, suggestions } = formula;
  const separator = session.info?.language?.separator ?? ",";
  const args = hint?.arguments.split(separator) ?? [];
  const origin = session.info?.sheets.find(
    (sheet) => sheet.id === draft.origin.sheetId,
  );
  return (
    <CommandCombobox
      store={store}
      width="18.75rem"
      floatingHeight="viewport"
      position={session.activeOnRight ? "bottom-start" : "bottom-end"}
      onOptionSubmit={(value) => formula.choose(Number(value))}
    >
      <CommandCombobox.DropdownTarget>
        <Group
          gap="xs"
          px="sm"
          h="2.5rem"
          wrap="nowrap"
          style={{ overflowX: "auto", whiteSpace: "nowrap" }}
          role="status"
        >
          <Badge>
            {origin?.name}
            {"!"}
            {addressName(draft.origin)}
          </Badge>
          {hint && (
            <MyoxusText>
              {hint.name}(
              {args.map((label, i) => (
                <span key={i}>
                  {i > 0 ? separator : ""}
                  {Math.min(help!.argument, args.length - 1) === i ? (
                    <strong>{label}</strong>
                  ) : (
                    label
                  )}
                </span>
              ))}
              )
            </MyoxusText>
          )}
          {help?.references.map((ref, i) => (
            <Badge key={i}>{ref.label}</Badge>
          ))}
          {help?.canPick && !hint && (
            <MyoxusText tone="secondary">
              {t["com.myoxus.workbook.pick"]()}
            </MyoxusText>
          )}
        </Group>
      </CommandCombobox.DropdownTarget>
      <CommandCombobox.Dropdown onMouseDown={(event) => event.preventDefault()}>
        <CommandCombobox.Options
          aria-label={t["com.myoxus.workbook.formula"]()}
        >
          {suggestions.map((item, index) => (
            <CommandCombobox.Option
              key={item.canonical}
              value={String(index)}
              selected={index === formula.selected}
            >
              <strong>{item.name}</strong>({item.arguments})
            </CommandCombobox.Option>
          ))}
        </CommandCombobox.Options>
      </CommandCombobox.Dropdown>
    </CommandCombobox>
  );
}
