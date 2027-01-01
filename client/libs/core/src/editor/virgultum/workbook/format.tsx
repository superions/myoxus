// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { useState } from "react";
import { useI18n } from "@myoxus/i18n";
import {
  BoldIcon,
  ChevronDownIcon,
  FontIcon,
  ItalicIcon,
  MinusIcon,
  MoreHorizontalIcon,
  NumberIcon,
  StrikeThroughIcon,
  TextAlignBottomIcon,
  TextAlignCenterIcon,
  TextAlignLeftIcon,
  TextAlignMediumIcon,
  TextAlignRightIcon,
  TextAlignTopIcon,
  TextBackgroundDuotoneIcon,
  TextColorIcon,
  UnderLineIcon,
  WrapIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MenuScrollableSection,
  MenuSeparator,
  MyoxusText,
  Stack,
  ToolbarRibbonGroup,
  ToolbarRibbonSelect,
} from "@myoxus/ui-facade";
import type {
  BorderPreset,
  NumberPreset,
  WorkbookSession,
} from "@virgultum/content/workbook";
import { TextUtils } from "@virgultum/editor/blocks/surface";
import { MergeMenu } from "./tools";

/** Read selectable font families exclusively from the server branding projection. */
function readServerFontFamilies(): string[] {
  try {
    return TextUtils.getFontFamilies();
  } catch {
    return [];
  }
}

const FONT_SIZES = [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48] as const;

const TEXT_COLORS = [
  "#1F2328",
  "#4B5563",
  "#6B7280",
  "#FFFFFF",
  "#C92A2A",
  "#D9480F",
  "#B45309",
  "#2B8A3E",
  "#087F5B",
  "#1864AB",
  "#364FC7",
  "#6741D9",
  "#9C36B5",
  "#A61E4D",
  "#5C3D2E",
  "#0B7285",
] as const;

const FILL_COLORS = [
  "#F3F4F6",
  "#E5E7EB",
  "#FEE2E2",
  "#FFEDD5",
  "#FEF3C7",
  "#DCFCE7",
  "#E0F2FE",
  "#EDE9FE",
  "#FCE7F3",
  "#CCFBF1",
  "#1F2937",
  "#1E3A5F",
  "#1B4332",
  "#7F1D1D",
  "#78350F",
  "#3B0764",
] as const;

function keepGridFocus(event: React.MouseEvent) {
  event.preventDefault();
}

function BorderGlyph({ preset }: { preset: BorderPreset }) {
  const faint = "currentColor";
  const top =
    preset === "ALL" ||
    preset === "OUTSIDE" ||
    preset === "TOP" ||
    preset === "TOP_AND_BOTTOM_DOUBLE";
  const bottom =
    preset === "ALL" || preset === "OUTSIDE" || preset === "BOTTOM";
  const bottomDouble =
    preset === "BOTTOM_DOUBLE" || preset === "TOP_AND_BOTTOM_DOUBLE";
  const left = preset === "ALL" || preset === "OUTSIDE" || preset === "LEFT";
  const right = preset === "ALL" || preset === "OUTSIDE" || preset === "RIGHT";
  const inner = preset === "ALL";
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
    >
      <rect
        x="2"
        y="2"
        width="12"
        height="12"
        stroke={faint}
        strokeOpacity="0.25"
        strokeWidth="1"
        strokeDasharray="1.5 1.5"
      />
      <line
        x1="8"
        y1="2"
        x2="8"
        y2="14"
        stroke={faint}
        strokeOpacity={inner ? "0.95" : "0.22"}
        strokeWidth={inner ? "1.3" : "1"}
        strokeDasharray={inner ? undefined : "1.5 1.5"}
      />
      <line
        x1="2"
        y1="8"
        x2="14"
        y2="8"
        stroke={faint}
        strokeOpacity={inner ? "0.95" : "0.22"}
        strokeWidth={inner ? "1.3" : "1"}
        strokeDasharray={inner ? undefined : "1.5 1.5"}
      />
      {top && (
        <line
          x1="1.5"
          y1="2"
          x2="14.5"
          y2="2"
          stroke="currentColor"
          strokeWidth="1.6"
        />
      )}
      {bottom && (
        <line
          x1="1.5"
          y1="14"
          x2="14.5"
          y2="14"
          stroke="currentColor"
          strokeWidth="1.6"
        />
      )}
      {bottomDouble && (
        <>
          <line
            x1="1.5"
            y1="12.2"
            x2="14.5"
            y2="12.2"
            stroke="currentColor"
            strokeWidth="1.1"
          />
          <line
            x1="1.5"
            y1="14.5"
            x2="14.5"
            y2="14.5"
            stroke="currentColor"
            strokeWidth="1.1"
          />
        </>
      )}
      {left && (
        <line
          x1="2"
          y1="1.5"
          x2="2"
          y2="14.5"
          stroke="currentColor"
          strokeWidth="1.6"
        />
      )}
      {right && (
        <line
          x1="14"
          y1="1.5"
          x2="14"
          y2="14.5"
          stroke="currentColor"
          strokeWidth="1.6"
        />
      )}
    </svg>
  );
}

function ColorPaletteGrid({
  colors,
  active,
  onSelect,
}: {
  colors: readonly string[];
  active: string | null | "mixed" | undefined;
  onSelect: (hex: string) => void;
}) {
  const normalized =
    typeof active === "string" ? active.toUpperCase() : undefined;
  return (
    <div className="workbook-color-palette">
      {colors.map((hex) => (
        <button
          key={hex}
          type="button"
          className="workbook-color-swatch"
          style={{ backgroundColor: hex }}
          data-selected={normalized === hex.toUpperCase() ? "true" : undefined}
          aria-label={hex}
          title={hex}
          onMouseDown={keepGridFocus}
          onClick={() => onSelect(hex)}
        />
      ))}
    </div>
  );
}

export function FormatActions({
  session,
  surface = "compact",
  disabled = false,
}: {
  session: WorkbookSession;
  surface?: "ribbon" | "compact";
  disabled?: boolean;
}) {
  const t = useI18n();
  const { edit, viewportWidth: width } = session;
  const state = edit.formatting;
  const [popup, setPopup] = useState<
    | "font"
    | "size"
    | "text-color"
    | "fill-color"
    | "borders"
    | "valign"
    | "number"
    | "more"
  >();
  const labels: Record<NumberPreset, string> = {
    GENERAL: t["com.myoxus.workbook.general"](),
    NUMBER: t["com.myoxus.workbook.number"](),
    COMMA: t["com.myoxus.workbook.comma"](),
    PERCENTAGE: t["com.myoxus.workbook.percentage"](),
    DATE: t["Date"](),
    EURO: "EUR · €",
    DOLLAR: "USD · $",
    POUND: "GBP · £",
  };
  const mixed = t["com.myoxus.workbook.mixed"]();
  const format = t["com.myoxus.workbook.format"]();
  const number = t["com.myoxus.workbook.number-format"]();
  const currentNumber =
    state.number === "mixed"
      ? mixed
      : state.number === "custom"
        ? t["com.myoxus.workbook.custom"]()
        : state.number
          ? labels[state.number]
          : number;
  const hint =
    state.disabled === "protected"
      ? t["com.myoxus.workbook.protected"]()
      : state.disabled === "format-range"
        ? t["com.myoxus.workbook.format-range"]()
        : undefined;
  const marked = (label: string, isMixed: boolean) =>
    isMixed ? label + " · " + mixed : label;

  const emphasis = [
    ["bold", BoldIcon, t["Bold"]()],
    ["italic", ItalicIcon, t["com.myoxus.keyboardShortcuts.italic"]()],
    ["underline", UnderLineIcon, t["com.myoxus.keyboardShortcuts.underline"]()],
    [
      "strike",
      StrikeThroughIcon,
      t["com.myoxus.keyboardShortcuts.strikethrough"](),
    ],
  ] as const;

  const hAlign = [
    ["LEFT", TextAlignLeftIcon, t["com.myoxus.editor.toolbar.align-left"]()],
    [
      "CENTER",
      TextAlignCenterIcon,
      t["com.myoxus.editor.toolbar.align-center"](),
    ],
    ["RIGHT", TextAlignRightIcon, t["com.myoxus.editor.toolbar.align-right"]()],
  ] as const;

  const vAlign = [
    ["TOP", TextAlignTopIcon, t["com.myoxus.editor.align.top"]()],
    ["CENTER", TextAlignMediumIcon, t["com.myoxus.workbook.align-middle"]()],
    ["BOTTOM", TextAlignBottomIcon, t["com.myoxus.editor.align.bottom"]()],
  ] as const;

  const borderPresets: readonly [BorderPreset, string][] = [
    ["ALL", t["com.myoxus.workbook.border-all"]()],
    ["OUTSIDE", t["com.myoxus.workbook.border-outside"]()],
    ["TOP", t["com.myoxus.workbook.border-top"]()],
    ["BOTTOM", t["com.myoxus.workbook.border-bottom"]()],
    ["BOTTOM_DOUBLE", t["com.myoxus.workbook.border-bottom-double"]()],
    [
      "TOP_AND_BOTTOM_DOUBLE",
      t["com.myoxus.workbook.border-top-bottom-double"](),
    ],
    ["LEFT", t["com.myoxus.workbook.border-left"]()],
    ["RIGHT", t["com.myoxus.workbook.border-right"]()],
    ["NONE", t["com.myoxus.workbook.border-none"]()],
  ];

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
      {numberItems(["GENERAL", "NUMBER", "COMMA", "PERCENTAGE", "DATE"])}
      <MenuSeparator />
      <MyoxusText tone="secondary" px="sm" typographySlot="body-small">
        {t["com.myoxus.workbook.currency"]()}
      </MyoxusText>
      {numberItems(["EURO", "DOLLAR", "POUND"])}
    </>
  );

  const serverFonts = surface === "ribbon" ? readServerFontFamilies() : [];
  const currentFont =
    typeof state.font === "string" &&
    state.font !== "mixed" &&
    state.font.trim().length > 0
      ? state.font.trim()
      : null;
  const normalizedCurrentFont = currentFont?.toLowerCase() ?? null;
  const matchedServerFont =
    normalizedCurrentFont !== null
      ? serverFonts.find(
          (family) => family.trim().toLowerCase() === normalizedCurrentFont,
        )
      : undefined;
  const externalFont =
    currentFont !== null && !matchedServerFont ? currentFont : null;

  const fontLabel =
    state.font === "mixed"
      ? mixed
      : (matchedServerFont ??
        externalFont ??
        t["com.myoxus.editor.toolbar.font-default"]());
  const resolvedFontSize =
    typeof state.fontSize === "number" ? Math.round(state.fontSize) : 11;
  const fontSizeLabel =
    state.fontSize === "mixed" ? "–" : String(resolvedFontSize);

  const stepFontSize = (direction: -1 | 1) => {
    if (disabled || hint) return;
    const next =
      direction > 0
        ? (FONT_SIZES.find((s) => s > resolvedFontSize) ??
          FONT_SIZES[FONT_SIZES.length - 1])
        : ([...FONT_SIZES].reverse().find((s) => s < resolvedFontSize) ??
          FONT_SIZES[0]);
    if (next !== resolvedFontSize) {
      edit.format({ fontSize: next });
    }
  };

  const textColorPreview =
    typeof state.foreground === "string"
      ? state.foreground
      : "var(--mantine-color-text)";
  const fillColorPreview =
    typeof state.background === "string" ? state.background : "transparent";

  const VAlignIcon =
    state.vertical === "mixed"
      ? MinusIcon
      : (vAlign.find(([key]) => key === state.vertical)?.[1] ??
        TextAlignBottomIcon);

  if (surface === "ribbon") {
    const blocked = disabled || Boolean(hint);
    const fontTitle = t["com.myoxus.editor.toolbar.font"]();
    const fontSizeTitle = t["com.myoxus.editor.toolbar.font-size"]();
    const incFontTitle = t["com.myoxus.workbook.increase-font-size"]();
    const decFontTitle = t["com.myoxus.workbook.decrease-font-size"]();
    const textColorTitle = t["com.myoxus.editor.toolbar.text-color"]();
    const fillColorTitle = t["com.myoxus.workbook.fill-color"]();
    const bordersTitle = t["com.myoxus.workbook.borders"]();
    const vAlignTitle = t["com.myoxus.workbook.vertical-alignment"]();
    const wrapTitle = t["com.myoxus.workbook.wrap-text"]();
    const decDecimalTitle = t["com.myoxus.workbook.decrease-decimal"]();
    const incDecimalTitle = t["com.myoxus.workbook.increase-decimal"]();

    return (
      <>
        {/* Excel-style Font group: Row 1 family/size/step, Row 2 emphasis/borders/colors */}
        <ToolbarRibbonGroup label={fontTitle}>
          <Group gap={2} wrap="nowrap">
            <Menu
              contentOptions={{ panelWidth: "comfortable", align: "start" }}
              rootOptions={{
                onOpenChange: (open) => setPopup(open ? "font" : undefined),
              }}
              items={
                hint ? (
                  <MyoxusText tone="secondary" px="sm">
                    {hint}
                  </MyoxusText>
                ) : (
                  <MenuScrollableSection maxHeight="default">
                    {externalFont && (
                      <>
                        <MenuItem
                          disabled
                          checked
                          data-testid="workbook-font-external"
                        >
                          <Stack gap="2xs" maw="15rem">
                            <MyoxusText
                              typographySlot="body-small"
                              truncate="end"
                            >
                              {externalFont}
                            </MyoxusText>
                            <MyoxusText
                              tone="secondary"
                              typographySlot="caption"
                              style={{ whiteSpace: "normal" }}
                            >
                              {t[
                                "com.myoxus.workbook.font-imported-unavailable"
                              ]()}
                            </MyoxusText>
                          </Stack>
                        </MenuItem>
                        <MenuSeparator />
                      </>
                    )}
                    <MenuItem
                      checked={
                        state.font !== undefined &&
                        state.font !== "mixed" &&
                        currentFont === null
                      }
                      onSelect={() => edit.format({ fontFamily: "" })}
                    >
                      {t["com.myoxus.editor.toolbar.font-default"]()}
                    </MenuItem>
                    {serverFonts.length > 0 && <MenuSeparator />}
                    {serverFonts.map((family) => (
                      <MenuItem
                        key={family}
                        checked={matchedServerFont === family}
                        onSelect={() => edit.format({ fontFamily: family })}
                      >
                        <span
                          style={{
                            fontFamily: TextUtils.wrapFontFamily(family),
                          }}
                        >
                          {family}
                        </span>
                      </MenuItem>
                    ))}
                  </MenuScrollableSection>
                )
              }
            >
              <ToolbarRibbonSelect
                width="9.75rem"
                data-testid="workbook-font-family"
                aria-label={fontTitle + " · " + fontLabel}
                disabled={disabled}
                aria-disabled={blocked}
                tooltip={hint ?? fontTitle}
                tooltipOptions={{
                  opened: popup === "font" ? false : undefined,
                }}
                onMouseDown={keepGridFocus}
              >
                {fontLabel}
              </ToolbarRibbonSelect>
            </Menu>

            <Menu
              contentOptions={{ align: "start" }}
              rootOptions={{
                onOpenChange: (open) => setPopup(open ? "size" : undefined),
              }}
              items={
                hint ? (
                  <MyoxusText tone="secondary" px="sm">
                    {hint}
                  </MyoxusText>
                ) : (
                  <MenuScrollableSection maxHeight="default">
                    {FONT_SIZES.map((sz) => (
                      <MenuItem
                        key={sz}
                        checked={
                          typeof state.fontSize === "number" &&
                          Math.round(state.fontSize) === sz
                        }
                        onSelect={() => edit.format({ fontSize: sz })}
                      >
                        {sz}
                      </MenuItem>
                    ))}
                  </MenuScrollableSection>
                )
              }
            >
              <ToolbarRibbonSelect
                width="3.75rem"
                data-testid="workbook-font-size"
                aria-label={fontSizeTitle + " · " + fontSizeLabel}
                disabled={disabled}
                aria-disabled={blocked}
                tooltip={hint ?? fontSizeTitle}
                tooltipOptions={{
                  opened: popup === "size" ? false : undefined,
                }}
                onMouseDown={keepGridFocus}
              >
                {fontSizeLabel}
              </ToolbarRibbonSelect>
            </Menu>

            <IconButton
              variant="plain"
              data-testid="workbook-font-size-increase"
              aria-label={`${incFontTitle} · A+`}
              disabled={disabled}
              aria-disabled={blocked}
              tooltip={hint ?? incFontTitle}
              onMouseDown={keepGridFocus}
              onClick={() => stepFontSize(1)}
            >
              <span className="workbook-glyph-btn" aria-hidden="true">
                A+
              </span>
            </IconButton>
            <IconButton
              variant="plain"
              data-testid="workbook-font-size-decrease"
              aria-label={`${decFontTitle} · A-`}
              disabled={disabled}
              aria-disabled={blocked}
              tooltip={hint ?? decFontTitle}
              onMouseDown={keepGridFocus}
              onClick={() => stepFontSize(-1)}
            >
              <span className="workbook-glyph-btn" aria-hidden="true">
                A-
              </span>
            </IconButton>
          </Group>

          <Group gap={2} wrap="nowrap">
            {emphasis.map(([key, Icon, label]) => (
              <IconButton
                key={key}
                variant={
                  state[key] === true
                    ? "solid"
                    : state[key] === "mixed"
                      ? "soft"
                      : "plain"
                }
                data-testid={`workbook-format-${key}`}
                aria-label={label}
                aria-pressed={state[key]}
                disabled={disabled}
                aria-disabled={blocked}
                tooltip={hint ?? marked(label, state[key] === "mixed")}
                onMouseDown={keepGridFocus}
                onClick={() => {
                  if (!blocked) edit.toggle(key);
                }}
              >
                <Icon />
              </IconButton>
            ))}

            <Menu
              contentOptions={{ panelWidth: "comfortable", align: "start" }}
              rootOptions={{
                onOpenChange: (open) => setPopup(open ? "borders" : undefined),
              }}
              items={
                hint ? (
                  <MyoxusText tone="secondary" px="sm">
                    {hint}
                  </MyoxusText>
                ) : (
                  <MenuScrollableSection maxHeight="default">
                    {borderPresets.map(([preset, label]) => (
                      <MenuItem
                        key={preset}
                        prefix={<BorderGlyph preset={preset} />}
                        onSelect={() => edit.format({ border: preset })}
                      >
                        {label}
                      </MenuItem>
                    ))}
                  </MenuScrollableSection>
                )
              }
            >
              <IconButton
                variant={state.hasBorder === true ? "soft" : "plain"}
                data-testid="workbook-borders"
                aria-label={bordersTitle}
                disabled={disabled}
                aria-disabled={blocked}
                tooltip={hint ?? bordersTitle}
                tooltipOptions={{
                  opened: popup === "borders" ? false : undefined,
                }}
                onMouseDown={keepGridFocus}
              >
                <BorderGlyph preset="ALL" />
              </IconButton>
            </Menu>

            <Menu
              contentOptions={{ align: "start" }}
              rootOptions={{
                open: popup === "fill-color",
                onOpenChange: (open) =>
                  setPopup(open ? "fill-color" : undefined),
              }}
              items={
                hint ? (
                  <MyoxusText tone="secondary" px="sm">
                    {hint}
                  </MyoxusText>
                ) : (
                  <>
                    <MyoxusText
                      tone="secondary"
                      px="sm"
                      pt="xs"
                      typographySlot="body-small"
                    >
                      {fillColorTitle}
                    </MyoxusText>
                    <ColorPaletteGrid
                      colors={FILL_COLORS}
                      active={state.background}
                      onSelect={(hex) => {
                        edit.format({ background: hex });
                        setPopup(undefined);
                      }}
                    />
                    <MenuSeparator />
                    <MenuItem
                      checked={state.background === null}
                      onSelect={() => {
                        edit.format({ background: "" });
                        setPopup(undefined);
                      }}
                    >
                      {t["com.myoxus.workbook.no-fill"]()}
                    </MenuItem>
                  </>
                )
              }
            >
              <IconButton
                variant={
                  typeof state.background === "string" ? "soft" : "plain"
                }
                data-testid="workbook-fill-color"
                aria-label={fillColorTitle}
                disabled={disabled}
                aria-disabled={blocked}
                tooltip={hint ?? fillColorTitle}
                tooltipOptions={{
                  opened: popup === "fill-color" ? false : undefined,
                }}
                onMouseDown={keepGridFocus}
              >
                <span className="workbook-color-icon">
                  <TextBackgroundDuotoneIcon />
                  <span
                    className="workbook-color-bar"
                    style={{ backgroundColor: fillColorPreview }}
                  />
                </span>
              </IconButton>
            </Menu>

            <Menu
              contentOptions={{ align: "start" }}
              rootOptions={{
                open: popup === "text-color",
                onOpenChange: (open) =>
                  setPopup(open ? "text-color" : undefined),
              }}
              items={
                hint ? (
                  <MyoxusText tone="secondary" px="sm">
                    {hint}
                  </MyoxusText>
                ) : (
                  <>
                    <MyoxusText
                      tone="secondary"
                      px="sm"
                      pt="xs"
                      typographySlot="body-small"
                    >
                      {textColorTitle}
                    </MyoxusText>
                    <ColorPaletteGrid
                      colors={TEXT_COLORS}
                      active={state.foreground}
                      onSelect={(hex) => {
                        edit.format({ foreground: hex });
                        setPopup(undefined);
                      }}
                    />
                    <MenuSeparator />
                    <MenuItem
                      checked={state.foreground === null}
                      onSelect={() => {
                        edit.format({ foreground: "" });
                        setPopup(undefined);
                      }}
                    >
                      {t["com.myoxus.workbook.auto-color"]()}
                    </MenuItem>
                  </>
                )
              }
            >
              <IconButton
                variant={
                  typeof state.foreground === "string" ? "soft" : "plain"
                }
                data-testid="workbook-text-color"
                aria-label={textColorTitle}
                disabled={disabled}
                aria-disabled={blocked}
                tooltip={hint ?? textColorTitle}
                tooltipOptions={{
                  opened: popup === "text-color" ? false : undefined,
                }}
                onMouseDown={keepGridFocus}
              >
                <span className="workbook-color-icon">
                  <TextColorIcon />
                  <span
                    className="workbook-color-bar"
                    style={{ backgroundColor: textColorPreview }}
                  />
                </span>
              </IconButton>
            </Menu>
          </Group>
        </ToolbarRibbonGroup>

        {/* Excel-style Alignment group: Row 1 vertical align + wrap, Row 2 horizontal align + merge */}
        <ToolbarRibbonGroup label={t["com.myoxus.workbook.alignment"]()}>
          <Group gap={2} wrap="nowrap">
            <Menu
              contentOptions={{ align: "start" }}
              rootOptions={{
                onOpenChange: (open) => setPopup(open ? "valign" : undefined),
              }}
              items={
                hint ? (
                  <MyoxusText tone="secondary" px="sm">
                    {hint}
                  </MyoxusText>
                ) : (
                  vAlign.map(([key, Icon, label]) => (
                    <MenuItem
                      key={key}
                      checked={state.vertical === key}
                      prefix={<Icon />}
                      onSelect={() => edit.format({ vertical: key })}
                    >
                      {label}
                    </MenuItem>
                  ))
                )
              }
            >
              <IconButton
                variant="plain"
                data-testid="workbook-valign"
                aria-label={vAlignTitle}
                disabled={disabled}
                aria-disabled={blocked}
                tooltip={
                  hint ?? marked(vAlignTitle, state.vertical === "mixed")
                }
                tooltipOptions={{
                  opened: popup === "valign" ? false : undefined,
                }}
                onMouseDown={keepGridFocus}
              >
                <VAlignIcon />
              </IconButton>
            </Menu>

            <IconButton
              variant={
                state.wrap === true
                  ? "solid"
                  : state.wrap === "mixed"
                    ? "soft"
                    : "plain"
              }
              data-testid="workbook-wrap-text"
              aria-label={wrapTitle}
              aria-pressed={state.wrap}
              disabled={disabled}
              aria-disabled={blocked}
              tooltip={hint ?? marked(wrapTitle, state.wrap === "mixed")}
              onMouseDown={keepGridFocus}
              onClick={() => {
                if (!blocked) edit.toggle("wrap");
              }}
            >
              <WrapIcon />
            </IconButton>
          </Group>

          <Group gap={2} wrap="nowrap">
            {hAlign.map(([key, Icon, label]) => {
              const active = state.horizontal === key;
              return (
                <IconButton
                  key={key}
                  variant={active ? "solid" : "plain"}
                  data-testid={`workbook-align-${key.toLowerCase()}`}
                  aria-label={label}
                  aria-pressed={active}
                  disabled={disabled}
                  aria-disabled={blocked}
                  tooltip={hint ?? label}
                  onMouseDown={keepGridFocus}
                  onClick={() => {
                    if (!blocked)
                      edit.format({ horizontal: active ? "GENERAL" : key });
                  }}
                >
                  <Icon />
                </IconButton>
              );
            })}

            <MergeMenu session={session} disabled={blocked} />
          </Group>
        </ToolbarRibbonGroup>

        {/* Excel-style Number group: Row 1 fixed-width format select, Row 2 currency/percent/decimals */}
        <ToolbarRibbonGroup label={t["com.myoxus.workbook.number"]()}>
          <Group gap={2} wrap="nowrap">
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
              <ToolbarRibbonSelect
                width="8rem"
                data-testid="workbook-number-format"
                aria-label={number + " · " + currentNumber}
                disabled={disabled}
                aria-disabled={blocked}
                tooltip={hint ?? number}
                tooltipOptions={{
                  opened: popup === "number" ? false : undefined,
                }}
                onMouseDown={keepGridFocus}
              >
                {currentNumber}
              </ToolbarRibbonSelect>
            </Menu>
          </Group>

          <Group gap={2} wrap="nowrap">
            <IconButton
              variant={state.number === "EURO" ? "soft" : "plain"}
              data-testid="workbook-format-euro"
              aria-label="EUR · €"
              aria-pressed={state.number === "EURO"}
              disabled={disabled}
              aria-disabled={blocked}
              tooltip={hint ?? "EUR · €"}
              onMouseDown={keepGridFocus}
              onClick={() => {
                if (!blocked) edit.format({ number: "EURO" });
              }}
            >
              <span className="workbook-glyph-btn" aria-hidden="true">
                €
              </span>
            </IconButton>

            <IconButton
              variant={state.number === "PERCENTAGE" ? "soft" : "plain"}
              data-testid="workbook-format-percent"
              aria-label={labels.PERCENTAGE}
              aria-pressed={state.number === "PERCENTAGE"}
              disabled={disabled}
              aria-disabled={blocked}
              tooltip={hint ?? labels.PERCENTAGE}
              onMouseDown={keepGridFocus}
              onClick={() => {
                if (!blocked) edit.format({ number: "PERCENTAGE" });
              }}
            >
              <span className="workbook-glyph-btn" aria-hidden="true">
                %
              </span>
            </IconButton>

            <IconButton
              variant="plain"
              data-testid="workbook-decimals-increase"
              aria-label={`${incDecimalTitle} · .00`}
              disabled={disabled}
              aria-disabled={blocked}
              tooltip={hint ?? incDecimalTitle}
              onMouseDown={keepGridFocus}
              onClick={() => {
                if (!blocked) edit.format({ decimals: "INCREASE" });
              }}
            >
              <span className="workbook-glyph-btn" aria-hidden="true">
                .00
              </span>
            </IconButton>

            <IconButton
              variant="plain"
              data-testid="workbook-decimals-decrease"
              aria-label={`${decDecimalTitle} · .0`}
              disabled={disabled}
              aria-disabled={blocked}
              tooltip={hint ?? decDecimalTitle}
              onMouseDown={keepGridFocus}
              onClick={() => {
                if (!blocked) edit.format({ decimals: "DECREASE" });
              }}
            >
              <span className="workbook-glyph-btn" aria-hidden="true">
                .0
              </span>
            </IconButton>
          </Group>
        </ToolbarRibbonGroup>
      </>
    );
  }

  const extended = width >= 900;
  const compact = width < 780;
  const alignment = t["com.myoxus.workbook.alignment"]();
  const alignMixed = state.horizontal === "mixed";
  const AlignIcon = alignMixed
    ? MinusIcon
    : (hAlign.find(([key]) => key === state.horizontal)?.[1] ??
      TextAlignLeftIcon);
  const more = extended ? alignment : format;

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
              aria-label={number + " · " + currentNumber}
              tooltip={hint ?? number}
              tooltipOptions={{
                opened: popup === "number" ? false : undefined,
              }}
              aria-disabled={!!hint}
              suffix={<ChevronDownIcon />}
              onMouseDown={keepGridFocus}
            >
              {currentNumber}
            </Button>
          ) : (
            <IconButton
              variant="plain"
              aria-label={number + " · " + currentNumber}
              tooltip={hint ?? number + " · " + currentNumber}
              tooltipOptions={{
                opened: popup === "number" ? false : undefined,
              }}
              aria-disabled={!!hint}
              onMouseDown={keepGridFocus}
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
            onMouseDown={keepGridFocus}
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
                    {number} · {currentNumber}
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
              {hAlign.map(([key, Icon, label]) => (
                <MenuItem
                  key={key}
                  checked={state.horizontal === key}
                  prefix={<Icon />}
                  onSelect={() => edit.format({ horizontal: key })}
                >
                  {label}
                </MenuItem>
              ))}
              <MenuSeparator />
              <MenuItem
                prefix={<WrapIcon />}
                checked={state.wrap === true}
                onSelect={() => edit.toggle("wrap")}
              >
                {t["com.myoxus.workbook.wrap-text"]()}
              </MenuItem>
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
          onMouseDown={keepGridFocus}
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
