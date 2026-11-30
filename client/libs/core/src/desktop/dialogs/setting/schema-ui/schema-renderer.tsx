// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  ColorDot,
  FormSelect,
  Input,
  Menu,
  MenuItem,
  MenuTrigger,
  RadioGroup,
  SettingsControlGroup,
  SettingsControlList,
  SettingsRow,
  SettingsSection,
  Slider,
  Switch,
} from "@myoxus/ui-facade";
import { useMyoxusTheme } from "@myoxus/ui-facade/provider";
import type { Color } from "@virgultum/editor/model";
import { ColorScheme, resolveColor } from "@virgultum/editor/model";
import type { ReactNode } from "react";

export type SettingOption<V extends string = string> = {
  readonly value: V;
  readonly label: string;
  readonly testId?: string;
};

export type SwatchEntry = {
  readonly key: string;
  readonly color: Color;
  readonly cssValue: string;
};

export type SettingFieldDescriptor =
  | {
      readonly kind: "switch";
      readonly id: string;
      readonly label: ReactNode;
      readonly description?: ReactNode;
      readonly checked: boolean;
      readonly disabled?: boolean;
      readonly testId?: string;
      readonly onChange: (checked: boolean) => void;
    }
  | {
      readonly kind: "segmented";
      readonly id: string;
      readonly label: ReactNode;
      readonly description?: ReactNode;
      readonly value: string;
      readonly options: readonly SettingOption[];
      readonly testId?: string;
      readonly onChange: (value: string) => void;
    }
  | {
      readonly kind: "select";
      readonly id: string;
      readonly label: ReactNode;
      readonly description?: ReactNode;
      readonly value: string;
      readonly options: readonly SettingOption[];
      readonly disabled?: boolean;
      readonly testId?: string;
      readonly onChange: (value: string) => void;
    }
  | {
      readonly kind: "color-swatch";
      readonly id: string;
      readonly label: ReactNode;
      readonly description?: ReactNode;
      readonly current: Color;
      readonly defaultColor?: Color;
      readonly palette: readonly SwatchEntry[];
      readonly testId?: string;
      readonly onChange: (color: Color) => void;
    }
  | {
      readonly kind: "slider";
      readonly id: string;
      readonly label: ReactNode;
      readonly description?: ReactNode;
      readonly value: number;
      readonly min: number;
      readonly max: number;
      readonly step?: number;
      readonly disabled?: boolean;
      readonly onChange: (value: number) => void;
    }
  | {
      readonly kind: "text";
      readonly id: string;
      readonly label: ReactNode;
      readonly description?: ReactNode;
      readonly value: string;
      readonly placeholder?: string;
      readonly disabled?: boolean;
      readonly testId?: string;
      readonly onChange: (value: string) => void;
    }
  | {
      readonly kind: "action";
      readonly id: string;
      readonly label: ReactNode;
      readonly description?: ReactNode;
      readonly control: ReactNode;
    }
  | {
      readonly kind: "custom";
      readonly id: string;
      readonly render: () => ReactNode;
    };

export interface SettingSectionSpec {
  readonly id: string;
  readonly testId?: string;
  readonly title: ReactNode;
  readonly description?: ReactNode;
  readonly preview?: ReactNode;
  readonly fields: readonly SettingFieldDescriptor[];
  readonly footer?: ReactNode;
}

/** Resolves the active Virgultum `ColorScheme` from the Myoxus theme runtime. */
export function useResolvedColorScheme(): ColorScheme {
  const { resolvedTheme } = useMyoxusTheme();
  return resolvedTheme === "dark" ? ColorScheme.Dark : ColorScheme.Light;
}

/** Compares two Virgultum `Color` tokens structurally for active palette selection. */
export function sameColorToken(a: Color, b: Color): boolean {
  if (typeof a === "string" && typeof b === "string") return a === b;
  if (typeof a === "object" && typeof b === "object") {
    return JSON.stringify(a) === JSON.stringify(b);
  }
  return false;
}

/** Localizes Virgultum palette keys via `com.myoxus.settings.editorSettings.edgeless.palette.*`. */
export function translatePaletteLabel(
  t: ReturnType<typeof useI18n>,
  rawKey: string,
): string {
  const normalized = rawKey
    .trim()
    .replace(/([a-z])([A-Z])/g, "$1-$2")
    .replace(/\s+/g, "-")
    .toLowerCase();
  const fullKey = `com.myoxus.settings.editorSettings.edgeless.palette.${normalized}`;
  const lookup = (t as unknown as Record<string, (() => string) | undefined>)[
    fullKey
  ];
  return typeof lookup === "function" ? lookup() : rawKey;
}

/**
 * Builds a theme-resolved swatch catalog from a Virgultum palette array.
 * For non-shape-text palettes in dark mode, Virgultum's `Black` token resolves
 * to white ink and `White` resolves to dark ink, so the visible label flips to
 * match what the user actually sees.
 */
export function buildPaletteEntries(
  palettes: readonly { readonly key: string; readonly value: Color }[],
  scheme: ColorScheme,
  isShapeText = false,
): SwatchEntry[] {
  return palettes.map(({ key, value }) => {
    let displayKey = key;
    if (!isShapeText && scheme === ColorScheme.Dark) {
      if (key === "Black") displayKey = "White";
      else if (key === "White") displayKey = "Black";
    }
    return {
      key: displayKey,
      color: value,
      cssValue: resolveColor(value, scheme),
    };
  });
}

function ColorSwatchField({
  field,
}: {
  field: Extract<SettingFieldDescriptor, { kind: "color-swatch" }>;
}) {
  const t = useI18n();
  const scheme = useResolvedColorScheme();
  const resolvedInput = field.current ?? field.defaultColor;
  const active =
    field.palette.find((entry) => sameColorToken(entry.color, resolvedInput)) ??
    (field.defaultColor
      ? field.palette.find((entry) =>
          sameColorToken(entry.color, field.defaultColor!),
        )
      : undefined) ??
    field.palette.find(
      (entry) => entry.cssValue === resolveColor(resolvedInput, scheme),
    );
  const label = active
    ? translatePaletteLabel(t, active.key)
    : resolveColor(resolvedInput, scheme);
  const swatchCss = active
    ? active.cssValue
    : resolveColor(resolvedInput, scheme);

  return (
    <SettingsRow name={field.label} desc={field.description}>
      <Menu
        items={
          <>
            {field.palette.map((entry) => (
              <MenuItem
                key={entry.key}
                prefixIcon={<ColorDot color={entry.cssValue} />}
                selected={sameColorToken(entry.color, resolvedInput)}
                onSelect={() => field.onChange(entry.color)}
              >
                {translatePaletteLabel(t, entry.key)}
              </MenuItem>
            ))}
          </>
        }
      >
        <MenuTrigger
          data-testid={field.testId}
          prefix={<ColorDot color={swatchCss} />}
        >
          {label}
        </MenuTrigger>
      </Menu>
    </SettingsRow>
  );
}

/** Renders a single typed `SettingFieldDescriptor` over `@myoxus/ui-facade`. */
export function SchemaSettingField({
  field,
}: {
  field: SettingFieldDescriptor;
}) {
  switch (field.kind) {
    case "switch":
      return (
        <SettingsRow
          name={field.label}
          desc={field.description}
          disabled={field.disabled}
        >
          <Switch
            checked={field.checked}
            disabled={field.disabled}
            testId={field.testId}
            onChange={field.onChange}
          />
        </SettingsRow>
      );
    case "segmented":
      return (
        <SettingsRow name={field.label} desc={field.description}>
          <RadioGroup
            items={field.options.map((opt) => ({
              value: opt.value,
              label: opt.label,
              testId: opt.testId,
            }))}
            value={field.value}
            onChange={field.onChange}
          />
        </SettingsRow>
      );
    case "select":
      return (
        <SettingsRow
          name={field.label}
          desc={field.description}
          disabled={field.disabled}
        >
          <FormSelect
            data-testid={field.testId}
            disabled={field.disabled}
            value={field.value}
            data={field.options.map((opt) => ({
              value: opt.value,
              label: opt.label,
            }))}
            onChange={(next) => {
              if (next !== null) field.onChange(next);
            }}
          />
        </SettingsRow>
      );
    case "color-swatch":
      return <ColorSwatchField field={field} />;
    case "slider":
      return (
        <SettingsRow
          name={field.label}
          desc={field.description}
          disabled={field.disabled}
        >
          <SettingsControlGroup stretch>
            <Slider
              block
              disabled={field.disabled}
              value={field.value}
              min={field.min}
              max={field.max}
              step={field.step ?? 1}
              onChange={field.onChange}
            />
          </SettingsControlGroup>
        </SettingsRow>
      );
    case "text":
      return (
        <SettingsRow name={field.label} desc={field.description}>
          <Input
            data-testid={field.testId}
            value={field.value}
            placeholder={field.placeholder}
            disabled={field.disabled}
            onChange={field.onChange}
          />
        </SettingsRow>
      );
    case "action":
      return (
        <SettingsRow name={field.label} desc={field.description}>
          {field.control}
        </SettingsRow>
      );
    case "custom":
      return <>{field.render()}</>;
  }
}

/** Declarative settings section powered by `SettingsSection` and `SettingsControlList`. */
export function SchemaSettingsSection({
  section,
}: {
  section: SettingSectionSpec;
}) {
  return (
    <SettingsSection
      title={section.title}
      description={section.description}
      testId={section.testId}
    >
      {section.preview}
      <SettingsControlList>
        {section.fields.map((field) => (
          <SchemaSettingField key={field.id} field={field} />
        ))}
      </SettingsControlList>
      {section.footer}
    </SettingsSection>
  );
}
