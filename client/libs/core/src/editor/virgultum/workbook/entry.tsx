// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import {
  CheckIcon,
  CloseIcon,
  EraserIcon,
  RedoIcon,
  UndoIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Group,
  IconButton,
  MyoxusText,
  MyoxusTextarea,
} from "@myoxus/ui-facade";
import { addressName, type WorkbookSession } from "@virgultum/content/workbook";
import { useLayoutEffect, useRef } from "react";

type Props = { session: WorkbookSession };

/** Both textareas render the same draft. On a field handoff the previous
 * selection wins over the pointer position of the receiving field. */
export function EntryField({
  session,
  field,
  expanded = false,
}: Props & { field: "formula" | "cell"; expanded?: boolean }) {
  const t = useI18n();
  const ref = useRef<HTMLTextAreaElement>(null);
  const { edit, info, detail, selectedCell } = session;
  const { draft } = edit;
  const inline = field === "cell";
  const active = draft?.field === field;
  const handover = () => {
    if (!draft || draft.composing || !ref.current) return;
    draft.field = field;
    ref.current.focus({ preventScroll: true });
    ref.current.setSelectionRange(draft.start, draft.end);
  };
  useLayoutEffect(() => {
    if (active && draft && ref.current) {
      ref.current.focus({ preventScroll: true });
      ref.current.setSelectionRange(draft.start, draft.end);
    }
  }, [active, draft]);
  const value = detail?.hidden
    ? t["com.myoxus.workbook.formula-hidden"]()
    : edit.enabled
      ? edit.source
      : detail?.formula
        ? "=" + detail.formula.replace(/^=/, "")
        : (selectedCell?.display ?? "");
  const readonly =
    !edit.available ||
    edit.locked ||
    (!draft &&
      ((!!selectedCell?.hasFormula && !detail) || session.viewport?.pending));
  return (
    <MyoxusTextarea
      ref={ref}
      data-testid={"workbook-" + field}
      aria-label={
        inline
          ? addressName(session.view!.active)
          : info?.preview
            ? t["com.myoxus.workbook.preview-value"]()
            : t["com.myoxus.workbook.formula"]()
      }
      value={draft?.text ?? value}
      wrap={expanded ? "soft" : "off"}
      rows={expanded ? 5 : 1}
      flex={inline ? undefined : "1 1 0"}
      miw={0}
      autoComplete="off"
      spellCheck={false}
      readOnly={readonly}
      aria-invalid={edit.problem === "invalid"}
      onMouseDown={(event) => {
        event.stopPropagation();
        if (draft && draft.field !== field) {
          event.preventDefault();
          handover();
        }
      }}
      onFocus={() => {
        if (draft && draft.field !== field) handover();
      }}
      onClick={() => {
        if (!readonly && !draft) edit.begin(field);
      }}
      onSelect={(event) => {
        if (draft?.field === field) {
          draft.start = event.currentTarget.selectionStart;
          draft.end = event.currentTarget.selectionEnd;
        }
      }}
      onChange={(text) => {
        if (!draft) edit.begin(field);
        const node = ref.current!;
        edit.change(text, node.selectionStart, node.selectionEnd);
      }}
      onCompositionStart={() => {
        if (!draft) edit.begin(field);
        if (edit.draft) edit.draft.composing = true;
      }}
      onCompositionEnd={() => {
        if (edit.draft) edit.draft.composing = false;
      }}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (
          event.nativeEvent.isComposing ||
          draft?.composing ||
          event.keyCode === 229
        )
          return;
        if (!draft) return;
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

export function EditActions({ session }: Props) {
  const { edit, info } = session;
  const t = useI18n();
  if (!edit.enabled) return null;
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
  const undo = t["Undo"](),
    redo = t["com.myoxus.workbook.redo"](),
    clear = t["com.myoxus.workbook.clear"]();
  return (
    <>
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
      <IconButton
        variant="plain"
        tooltip={clear}
        aria-label={clear}
        onClick={() => edit.clear()}
      >
        <EraserIcon />
      </IconButton>
    </>
  );
}
export function EditProblem({ session }: Props) {
  const { edit } = session;
  const t = useI18n();
  if (!edit.problem) return null;
  const message = t[`com.myoxus.workbook.${edit.problem}`]();
  return (
    <Group gap="xs" px="sm" role="alert">
      <MyoxusText tone={edit.problem === "finish" ? "secondary" : "danger"}>
        {message}
      </MyoxusText>
      {edit.problem === "uncertain" || edit.problem === "confirm-excel" ? (
        <Button onClick={() => edit.retry()}>
          {edit.problem === "uncertain" ? t["Retry"]() : t["Confirm"]()}
        </Button>
      ) : null}
      {!edit.pending && (
        <Button onClick={() => edit.cancel()}>{t["Cancel"]()}</Button>
      )}
    </Group>
  );
}
