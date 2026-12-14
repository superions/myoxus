// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { useState } from "react";
import { useI18n } from "@myoxus/i18n";
import {
  BoldIcon,
  FontIcon,
  ItalicIcon,
  UnderLineIcon,
  NumberIcon,
  TextAlignLeftIcon,
  TextAlignCenterIcon,
  TextAlignRightIcon,
  ChevronDownIcon,
  MinusIcon,
  MoreHorizontalIcon,
} from "@myoxus/icons/react";
import {
  Button,
  IconButton,
  Menu,
  MenuItem,
  MenuSeparator,
  MenuScrollableSection,
  MyoxusText,
} from "@myoxus/ui-facade";
import type {
  NumberPreset,
  WorkbookSession,
} from "@virgultum/content/workbook";

export function FormatActions({ session }: { session: WorkbookSession }) {
  const t = useI18n();
  const { edit, viewportWidth: width } = session;
  const state = edit.formatting;
  const [popup, setPopup] = useState<"number" | "more">();
  const labels: Record<NumberPreset, string> = {
    GENERAL: t["com.myoxus.workbook.general"](),
    NUMBER: t["com.myoxus.workbook.number"](),
    PERCENTAGE: t["com.myoxus.workbook.percentage"](),
    DATE: t["Date"](),
    EURO: "EUR · €",
    DOLLAR: "USD · $",
    POUND: "GBP · £",
  };
  const mixed = t["com.myoxus.workbook.mixed"]();
  const format = t["com.myoxus.workbook.format"]();
  const number = t["com.myoxus.workbook.number-format"]();
  const current =
    state.number === "mixed"
      ? mixed
      : state.number === "custom"
        ? t["com.myoxus.workbook.custom"]()
        : state.number
          ? labels[state.number]
          : number;
  const hint = state.disabled
    ? t[`com.myoxus.workbook.${state.disabled}`]()
    : undefined;
  const emphasis = [
    ["bold", BoldIcon, t["Bold"]()],
    ["italic", ItalicIcon, t["com.myoxus.keyboardShortcuts.italic"]()],
    ["underline", UnderLineIcon, t["com.myoxus.keyboardShortcuts.underline"]()],
  ] as const;
  const align = [
    ["LEFT", TextAlignLeftIcon, t["com.myoxus.editor.toolbar.align-left"]()],
    [
      "CENTER",
      TextAlignCenterIcon,
      t["com.myoxus.editor.toolbar.align-center"](),
    ],
    ["RIGHT", TextAlignRightIcon, t["com.myoxus.editor.toolbar.align-right"]()],
  ] as const;
  const numberItems = (keys: NumberPreset[]) =>
    keys.map((key) => (
      <MenuItem
        key={key}
        checked={state.number === key}
        onSelect={() => edit.format({ number: key })}
      >
        {labels[key]}
      </MenuItem>
    ));
  const numbers = (
    <>
      {numberItems(["GENERAL", "NUMBER", "PERCENTAGE", "DATE"])}
      <MenuSeparator />
      <MyoxusText tone="secondary" px="sm" typographySlot="body-small">
        {t["com.myoxus.workbook.currency"]()}
      </MyoxusText>
      {numberItems(["EURO", "DOLLAR", "POUND"])}
    </>
  );
  const extended = width >= 900;
  const compact = width < 780;
  const alignment = t["com.myoxus.workbook.alignment"]();
  const alignMixed = state.horizontal === "mixed";
  const AlignIcon = alignMixed
    ? MinusIcon
    : (align.find(([key]) => key === state.horizontal)?.[1] ??
      TextAlignLeftIcon);
  const more = extended ? alignment : format;
  const marked = (label: string, isMixed: boolean) =>
    isMixed ? label + " · " + mixed : label;
  return (
    <>
      {!compact && (
        <Menu
          rootOptions={{
            onOpenChange: (open) => setPopup(open ? "number" : undefined),
          }}
          items={
            hint ? (
              <MyoxusText tone="secondary" px="sm">
                {hint}
              </MyoxusText>
            ) : (
              numbers
            )
          }
        >
          {width >= 1100 || (extended && state.number === "mixed") ? (
            <Button
              variant="plain"
              aria-label={number + " · " + current}
              tooltip={hint ?? number}
              tooltipOptions={{
                opened: popup === "number" ? false : undefined,
              }}
              aria-disabled={!!hint}
              suffix={<ChevronDownIcon />}
            >
              {current}
            </Button>
          ) : (
            <IconButton
              variant="plain"
              aria-label={number + " · " + current}
              tooltip={hint ?? number + " · " + current}
              tooltipOptions={{
                opened: popup === "number" ? false : undefined,
              }}
              aria-disabled={!!hint}
            >
              {state.number === "mixed" ? <MinusIcon /> : <NumberIcon />}
            </IconButton>
          )}
        </Menu>
      )}
      {extended &&
        emphasis.map(([key, Icon, label]) => (
          <IconButton
            key={key}
            variant={
              state[key] === true
                ? "solid"
                : state[key] === "mixed"
                  ? "soft"
                  : "plain"
            }
            aria-label={label}
            aria-pressed={state[key]}
            aria-disabled={!!hint}
            tooltip={hint ?? marked(label, state[key] === "mixed")}
            onClick={() => edit.toggle(key)}
          >
            <Icon />
          </IconButton>
        ))}
      <Menu
        contentOptions={{ panelWidth: "comfortable", align: "start" }}
        rootOptions={{
          onOpenChange: (open) => setPopup(open ? "more" : undefined),
        }}
        items={
          hint ? (
            <MyoxusText tone="secondary" px="sm">
              {hint}
            </MyoxusText>
          ) : (
            <MenuScrollableSection maxHeight="default">
              {compact && (
                <>
                  <MyoxusText
                    tone="secondary"
                    px="sm"
                    typographySlot="body-small"
                  >
                    {number} · {current}
                  </MyoxusText>
                  {numbers}
                  <MenuSeparator />
                </>
              )}
              {!extended && (
                <>
                  {emphasis.map(([key, Icon, label]) => (
                    <MenuItem
                      key={key}
                      prefix={<Icon />}
                      checked={state[key] === true}
                      suffix={state[key] === "mixed" ? mixed : undefined}
                      onSelect={() => edit.toggle(key)}
                    >
                      {label}
                    </MenuItem>
                  ))}
                  <MenuSeparator />
                </>
              )}
              <MyoxusText tone="secondary" px="sm" typographySlot="body-small">
                {marked(alignment, alignMixed)}
              </MyoxusText>
              <MenuItem
                checked={state.horizontal === "GENERAL"}
                onSelect={() => edit.format({ horizontal: "GENERAL" })}
              >
                {t["com.myoxus.workbook.auto-align"]()}
              </MenuItem>
              {align.map(([key, Icon, label]) => (
                <MenuItem
                  key={key}
                  checked={state.horizontal === key}
                  prefix={<Icon />}
                  onSelect={() => edit.format({ horizontal: key })}
                >
                  {label}
                </MenuItem>
              ))}
            </MenuScrollableSection>
          )
        }
      >
        <IconButton
          variant="plain"
          aria-label={more}
          tooltip={
            hint ??
            marked(more, alignMixed || (compact && state.number === "mixed"))
          }
          tooltipOptions={{ opened: popup === "more" ? false : undefined }}
        >
          {extended ? (
            <AlignIcon />
          ) : compact ? (
            <FontIcon />
          ) : (
            <MoreHorizontalIcon />
          )}
        </IconButton>
      </Menu>
    </>
  );
}
