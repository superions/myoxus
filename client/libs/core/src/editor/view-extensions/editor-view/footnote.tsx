// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import { useSignalValue } from "@myoxus/core/modules/doc-info/utils";
import type { ReadonlySignal } from "@preact/signals-core";
import type { MountReactPortal } from "@myoxus/core/editor/portal";
import {
  Button,
  Group,
  InlineActionButton,
  Menu,
  MenuItem,
  MenuScrollableSection,
  MenuSeparator,
  MyoxusText,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  formatLocalNoteMarker,
  formatLocalNoteNumber,
} from "@virgultum/core/commands";
import {
  FootnoteReactHostExtension,
  type FootnoteHeaderHostProps,
  type FootnoteInsertionHostProps,
  type FootnoteMarkerHostProps,
} from "@virgultum/editor/shared/services";
import { useRef } from "react";
import { ArrowLeftIcon, MoreHorizontalIcon, TrashIcon } from "@myoxus/icons";

export function FootnoteInsertion({
  placement,
  definitions,
  choose,
  cancel,
}: FootnoteInsertionHostProps) {
  const t = useI18n();
  const chosen = useRef(false);
  return (
    <Menu
      rootOptions={{
        defaultOpen: true,
        onClose: () => {
          if (!chosen.current) cancel();
        },
      }}
      items={
        <MenuScrollableSection>
          <MenuItem
            onSelect={() => {
              chosen.current = true;
              choose();
            }}
          >
            {placement === "endnote"
              ? t["com.myoxus.editor.endnote.new"]()
              : t["com.myoxus.editor.footnote.new"]()}
          </MenuItem>
          {definitions.map((definition) => (
            <MenuItem
              key={definition.id}
              onSelect={() => {
                chosen.current = true;
                choose(definition.id);
              }}
            >
              {noteName(
                t,
                definition.placement,
                definition.number,
                definition.numberStyle,
              )}
              {definition.excerpt && (
                <MyoxusText>{definition.excerpt}</MyoxusText>
              )}
            </MenuItem>
          ))}
        </MenuScrollableSection>
      }
    >
      <Button>
        {placement === "endnote"
          ? t["com.myoxus.editor.endnote"]()
          : t["com.myoxus.editor.footnote"]()}
      </Button>
    </Menu>
  );
}
function noteName(
  t: ReturnType<typeof useI18n>,
  placement: FootnoteHeaderHostProps["placement"],
  number?: number,
  numberStyle?: FootnoteHeaderHostProps["numberStyle"],
) {
  if (!placement) return t["com.myoxus.editor.note.missing"]();
  if (number === undefined)
    return placement === "endnote"
      ? t["com.myoxus.editor.endnote.unreferenced"]()
      : t["com.myoxus.editor.footnote.unreferenced"]();
  const label = formatLocalNoteNumber(
    placement,
    number,
    numberStyle,
    t.language,
  );
  return placement === "endnote"
    ? t["com.myoxus.editor.endnote.reference"]({ label })
    : t["com.myoxus.editor.footnote.reference"]({ label });
}
export function FootnoteMarker({
  label,
  hasPreview,
  placement,
  number,
  numberStyle,
  missing,
  navigate,
}: FootnoteMarkerHostProps) {
  const t = useI18n();
  const name =
    label !== undefined
      ? t["com.myoxus.editor.footnote.reference"]({ label })
      : missing
        ? t["com.myoxus.editor.note.missing"]()
        : noteName(t, placement, number, numberStyle);
  return (
    <Tooltip content={hasPreview ? undefined : name}>
      <InlineActionButton
        aria-label={name}
        data-footnote-missing={missing || undefined}
        onClick={navigate}
        onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === " ") {
            event.preventDefault();
            event.stopPropagation();
            navigate();
          }
        }}
      >
        {label ??
          formatLocalNoteMarker(placement, number, numberStyle, t.language)}
      </InlineActionButton>
    </Tooltip>
  );
}
export function FootnoteHeader({
  titleId,
  placement,
  number,
  numberStyle,
  readonly,
  canReturn,
  returnToMarker,
  remove,
  changePlacement,
  changeNumberStyle,
}: FootnoteHeaderHostProps) {
  const t = useI18n();
  return (
    <Group onKeyDown={(event) => event.stopPropagation()}>
      <MyoxusText id={titleId}>
        {noteName(t, placement, number, numberStyle)}
      </MyoxusText>
      <Tooltip content={t["com.myoxus.editor.footnote.return"]()}>
        <InlineActionButton
          aria-label={t["com.myoxus.editor.footnote.return"]()}
          disabled={!canReturn}
          onClick={returnToMarker}
        >
          <ArrowLeftIcon />
        </InlineActionButton>
      </Tooltip>
      {!readonly && (
        <Menu
          items={
            <>
              <MenuItem
                checked={placement === "footnote"}
                onSelect={() => changePlacement("footnote")}
              >
                {t["com.myoxus.editor.footnote"]()}
              </MenuItem>
              <MenuItem
                checked={placement === "endnote"}
                onSelect={() => changePlacement("endnote")}
              >
                {t["com.myoxus.editor.endnote"]()}
              </MenuItem>
              {placement === "endnote" && changeNumberStyle && (
                <>
                  <MenuSeparator />
                  <MenuItem
                    checked={numberStyle !== "lower-roman"}
                    onSelect={() => changeNumberStyle("decimal")}
                  >
                    {t[
                      "com.myoxus.pdf-export.dialog.option.page-numbering.arabic"
                    ]()}
                  </MenuItem>
                  <MenuItem
                    checked={numberStyle === "lower-roman"}
                    onSelect={() => changeNumberStyle("lower-roman")}
                  >
                    {t[
                      "com.myoxus.pdf-export.dialog.option.page-numbering.roman"
                    ]()}
                  </MenuItem>
                </>
              )}
              <MenuSeparator />
              <MenuItem
                type="danger"
                prefixIcon={<TrashIcon />}
                onSelect={remove}
              >
                {t["com.myoxus.editor.note.delete"]()}
              </MenuItem>
            </>
          }
        >
          <InlineActionButton
            aria-label={t["com.myoxus.editor.toolbar.more"]()}
          >
            <MoreHorizontalIcon />
          </InlineActionButton>
        </Menu>
      )}
    </Group>
  );
}
function BoundMarker({
  state,
}: {
  state: ReadonlySignal<FootnoteMarkerHostProps>;
}) {
  return <FootnoteMarker {...useSignalValue(state)} />;
}

function BoundHeader({
  state,
}: {
  state: ReadonlySignal<FootnoteHeaderHostProps>;
}) {
  return <FootnoteHeader {...useSignalValue(state)} />;
}

export function patchFootnoteHost(mount: MountReactPortal) {
  return FootnoteReactHostExtension({
    mountInsertion: (anchor, props) =>
      mount(anchor, <FootnoteInsertion {...props} />),
    mountMarker: (anchor, state) =>
      mount(anchor, <BoundMarker state={state} />),
    mountHeader: (anchor, state) =>
      mount(anchor, <BoundHeader state={state} />),
  });
}
