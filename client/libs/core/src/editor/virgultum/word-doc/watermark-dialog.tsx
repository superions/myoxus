// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  Button,
  Checkbox,
  Group,
  Input,
  Modal,
  MyoxusText,
  Select,
  SettingsNotice,
  Stack,
} from "@myoxus/ui-facade";
import {
  DEFAULT_WORD_THEME_COLORS,
  rgbToHex,
  sanitizeWordFontName,
  WORD_HIGHLIGHT_BY_ID,
  type WordDocSession,
  type WordThemeColorSlot,
} from "@virgultum/content/word-doc";
import {
  clearWatermark,
  getWatermark,
  updateWatermark,
  type WordDocWatermark,
} from "@virgultum/content/word-doc/section-ops";
import { TextUtils } from "@virgultum/editor/blocks/surface";
import {
  type CSSProperties,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

const DEFAULT_WATERMARK_RGB: readonly [number, number, number] =
  WORD_HIGHLIGHT_BY_ID.get("gray25")?.rgb ?? [192, 192, 192];

export interface WordDocWatermarkDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly session: WordDocSession;
  readonly readonly: boolean;
  readonly onRestoreEditorFocus?: () => void;
}

function readServerFontFamilies(): string[] {
  try {
    return TextUtils.getFontFamilies();
  } catch {
    return [];
  }
}

function isSameRgb(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): boolean {
  return a[0] === b[0] && a[1] === b[1] && a[2] === b[2];
}

/**
 * Watermark configuration modal (`WD-07c`) backed by `meta.settings.watermark`
 * via `getWatermark` / `updateWatermark` / `clearWatermark`.
 */
export function WordDocWatermarkDialog({
  open,
  onOpenChange,
  session,
  readonly,
  onRestoreEditorFocus,
}: WordDocWatermarkDialogProps) {
  const t = useI18n();
  const disabled = readonly || session.readonly;
  const initialWatermarkRef = useRef<WordDocWatermark | null>(null);

  const [serverFonts, setServerFonts] = useState<string[]>([]);
  const [hasExisting, setHasExisting] = useState(false);
  const [text, setText] = useState("");
  const [font, setFont] = useState("Aptos");
  const [diagonal, setDiagonal] = useState(true);
  const [semitransparent, setSemitransparent] = useState(true);
  const [colorRgb, setColorRgb] = useState<[number, number, number]>([
    DEFAULT_WATERMARK_RGB[0],
    DEFAULT_WATERMARK_RGB[1],
    DEFAULT_WATERMARK_RGB[2],
  ]);
  const [colorSlot, setColorSlot] = useState<
    WordThemeColorSlot | "defaultGray" | null
  >("defaultGray");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const closeAndRestoreFocus = useCallback(() => {
    onOpenChange(false);
    onRestoreEditorFocus?.();
  }, [onOpenChange, onRestoreEditorFocus]);

  useEffect(() => {
    if (!open) return;
    const loadedFonts = readServerFontFamilies();
    setServerFonts(loadedFonts);

    const current = getWatermark(session.ydoc);
    initialWatermarkRef.current = current;
    setHasExisting(Boolean(current));
    setText(current?.text ?? "");
    const resolvedFont =
      (current?.font ?? "").trim() || loadedFonts[0] || "Aptos";
    setFont(resolvedFont);
    setDiagonal(current?.diagonal ?? true);
    setSemitransparent(current?.semitransparent ?? true);
    const rgb: [number, number, number] = current
      ? [current.color[0], current.color[1], current.color[2]]
      : [
          DEFAULT_WATERMARK_RGB[0],
          DEFAULT_WATERMARK_RGB[1],
          DEFAULT_WATERMARK_RGB[2],
        ];
    setColorRgb(rgb);
    if (isSameRgb(rgb, DEFAULT_WATERMARK_RGB)) {
      setColorSlot("defaultGray");
    } else {
      const hit = DEFAULT_WORD_THEME_COLORS.find((e) => isSameRgb(rgb, e.rgb));
      setColorSlot(hit?.slot ?? null);
    }
    setErrorMsg(null);
  }, [open, session]);

  const themeSlotLabels = useMemo<Record<WordThemeColorSlot, string>>(
    () => ({
      dk1: t["com.myoxus.word-doc.color.dk1"](),
      lt1: t["com.myoxus.word-doc.color.lt1"](),
      dk2: t["com.myoxus.word-doc.color.dk2"](),
      lt2: t["com.myoxus.word-doc.color.lt2"](),
      accent1: t["com.myoxus.word-doc.color.accent1"](),
      accent2: t["com.myoxus.word-doc.color.accent2"](),
      accent3: t["com.myoxus.word-doc.color.accent3"](),
      accent4: t["com.myoxus.word-doc.color.accent4"](),
      accent5: t["com.myoxus.word-doc.color.accent5"](),
      accent6: t["com.myoxus.word-doc.color.accent6"](),
      hlink: t["com.myoxus.word-doc.color.hlink"](),
      folHlink: t["com.myoxus.word-doc.color.fol-hlink"](),
    }),
    [t],
  );

  const fontOptions = useMemo(() => {
    const unique = new Set<string>(["Aptos", ...serverFonts]);
    if (font.trim()) unique.add(font.trim());
    return [...unique].map((name) => ({ value: name, label: name }));
  }, [font, serverFonts]);

  const presets = useMemo(
    () => [
      {
        id: "confidential",
        label: t["com.myoxus.word-doc.layout.watermark.preset-confidential"](),
      },
      {
        id: "draft",
        label: t["com.myoxus.word-doc.layout.watermark.preset-draft"](),
      },
      {
        id: "do-not-copy",
        label: t["com.myoxus.word-doc.layout.watermark.preset-do-not-copy"](),
      },
    ],
    [t],
  );

  const handleApply = useCallback(() => {
    if (disabled) return;
    const trimmed = text.trim();
    if (!trimmed) {
      setErrorMsg(t["com.myoxus.word-doc.layout.watermark.text-required"]());
      return;
    }
    const cleanFont = sanitizeWordFontName(font) ?? "Aptos";
    const prev = initialWatermarkRef.current;
    const preserveSize =
      prev?.size && prev.text === trimmed && prev.diagonal === diagonal
        ? prev.size
        : undefined;
    updateWatermark(
      session.ydoc,
      {
        text: trimmed,
        font: cleanFont,
        color: colorRgb,
        diagonal,
        semitransparent,
        ...(preserveSize ? { size: preserveSize } : {}),
      },
      session.localOrigin,
    );
    closeAndRestoreFocus();
  }, [
    closeAndRestoreFocus,
    colorRgb,
    diagonal,
    disabled,
    font,
    semitransparent,
    session,
    t,
    text,
  ]);

  const handleRemove = useCallback(() => {
    if (disabled) return;
    clearWatermark(session.ydoc, session.localOrigin);
    closeAndRestoreFocus();
  }, [closeAndRestoreFocus, disabled, session]);

  return (
    <Modal
      open={open}
      scrollable
      returnFocus={false}
      onOpenChange={(next) => {
        if (!next) closeAndRestoreFocus();
      }}
      title={t["com.myoxus.word-doc.layout.watermark.label"]()}
      contentOptions={{ "data-testid": "word-doc-watermark-dialog" }}
    >
      <Stack gap="sm">
        <Group gap="xs" wrap="wrap">
          {presets.map((preset) => (
            <Button
              key={preset.id}
              size="compact"
              variant={text.trim() === preset.label ? "primary" : "secondary"}
              disabled={disabled}
              data-testid={`word-doc-watermark-preset-${preset.id}`}
              onClick={() => {
                setText(preset.label);
                if (errorMsg) setErrorMsg(null);
              }}
            >
              {preset.label}
            </Button>
          ))}
        </Group>

        <Input
          label={t["com.myoxus.word-doc.layout.watermark.text"]()}
          value={text}
          maxLength={200}
          block
          disabled={disabled}
          data-testid="word-doc-watermark-text-input"
          onChange={(val) => {
            setText(val);
            if (errorMsg) setErrorMsg(null);
          }}
          onEnter={handleApply}
        />

        <Group gap="sm" grow>
          <Select
            label={t["com.myoxus.editor.toolbar.font"]()}
            value={font}
            block
            disabled={disabled}
            data={fontOptions}
            data-testid="word-doc-watermark-font-select"
            onChange={(val) => {
              if (val) setFont(val);
            }}
          />
          <Select
            label={t["com.myoxus.word-doc.layout.watermark.layout"]()}
            value={diagonal ? "diagonal" : "horizontal"}
            block
            disabled={disabled}
            data={[
              {
                value: "diagonal",
                label: t["com.myoxus.word-doc.layout.watermark.diagonal"](),
              },
              {
                value: "horizontal",
                label: t["com.myoxus.word-doc.layout.watermark.horizontal"](),
              },
            ]}
            data-testid="word-doc-watermark-layout-select"
            onChange={(val) => {
              if (val) setDiagonal(val === "diagonal");
            }}
          />
        </Group>

        <Checkbox
          checked={semitransparent}
          disabled={disabled}
          label={t["com.myoxus.word-doc.layout.watermark.semitransparent"]()}
          data-testid="word-doc-watermark-semi-checkbox"
          onChange={(_ev, checked) => setSemitransparent(checked)}
        />

        <Stack gap="2xs">
          <Group justify="space-between" align="center">
            <MyoxusText typographySlot="label-compact" tone="secondary">
              {t["com.myoxus.editor.toolbar.text-color"]()}
            </MyoxusText>
            <Button
              size="compact"
              variant={colorSlot === "defaultGray" ? "secondary" : "plain"}
              disabled={disabled}
              onClick={() => {
                setColorRgb([
                  DEFAULT_WATERMARK_RGB[0],
                  DEFAULT_WATERMARK_RGB[1],
                  DEFAULT_WATERMARK_RGB[2],
                ]);
                setColorSlot("defaultGray");
              }}
            >
              {t["com.myoxus.word-doc.highlight.gray25"]()}
            </Button>
          </Group>
          <div className="word-doc-color-row">
            {DEFAULT_WORD_THEME_COLORS.map((entry) => {
              const isSelected = colorSlot === entry.slot;
              const swatchStyle: CssVarsStyle = {
                "--word-swatch-bg": rgbToHex(entry.rgb),
                ...(isSelected
                  ? {
                      outline:
                        "0.125rem solid var(--mantine-primary-color-filled)",
                      outlineOffset: "0.0625rem",
                    }
                  : {}),
              };
              const label = themeSlotLabels[entry.slot];
              return (
                <button
                  key={entry.slot}
                  type="button"
                  disabled={disabled}
                  className="word-doc-color-swatch"
                  style={swatchStyle}
                  title={label}
                  aria-label={label}
                  aria-pressed={isSelected}
                  data-testid={`word-doc-watermark-color-${entry.slot}`}
                  onClick={() => {
                    setColorRgb([entry.rgb[0], entry.rgb[1], entry.rgb[2]]);
                    setColorSlot(entry.slot);
                  }}
                />
              );
            })}
          </div>
        </Stack>

        {errorMsg ? (
          <SettingsNotice tone="error">{errorMsg}</SettingsNotice>
        ) : null}

        <Group justify="space-between" gap="xs">
          <div>
            {hasExisting ? (
              <Button
                variant="error"
                disabled={disabled}
                data-testid="word-doc-watermark-remove-btn"
                onClick={handleRemove}
              >
                {t["com.myoxus.word-doc.layout.watermark.remove"]()}
              </Button>
            ) : null}
          </div>
          <Group gap="xs">
            <Button variant="secondary" onClick={closeAndRestoreFocus}>
              {t["Cancel"]()}
            </Button>
            <Button
              variant="primary"
              disabled={disabled}
              data-testid="word-doc-watermark-apply-btn"
              onClick={handleApply}
            >
              {t["Apply"]()}
            </Button>
          </Group>
        </Group>
      </Stack>
    </Modal>
  );
}
