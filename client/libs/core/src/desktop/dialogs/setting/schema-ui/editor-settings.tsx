// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { EditorReadingSizeSelect } from "@myoxus/core/components/editor-reading-size";
import { DesktopApiService } from "@myoxus/core/modules/desktop-api";
import {
  type EditorSettingSchema,
  EditorSettingService,
  edgelessTextSizeOptions,
  formatEdgelessTextSizeLabel,
} from "@myoxus/core/modules/editor-setting";
import { SpellCheckSettingService } from "@myoxus/core/modules/editor-setting/services/spell-check-setting";
import { FeatureFlagService } from "@myoxus/core/modules/feature-flag";
import { ServerService } from "@myoxus/core/modules/server";
import { Trans, useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { cssVar } from "@myoxus/theme";
import {
  Box,
  ConfirmModal,
  Group,
  InlineActionButton,
  MyoxusText,
  RadioGroup,
  SettingsControlGroup,
  SettingsInlineControl,
  SettingsPage,
  SettingsRow,
  SettingsSection,
  SettingsStatusText,
  Stack,
  Switch,
} from "@myoxus/ui-facade";
import { TextUtils } from "@virgultum/editor/blocks/surface";
import {
  type Color,
  ConnectorMode,
  DefaultTheme,
  FontStyle,
  FontWeight,
  LineWidth,
  NOTE_SHADOWS,
  NoteCorners,
  NoteShadow,
  PointStyle,
  resolveColor,
  type ShapeName,
  ShapeStyle,
  ShapeType,
  StrokeStyle,
  TextAlign,
} from "@virgultum/editor/model";
import { useMemo, useState } from "react";

import { EdgelessStylePreview } from "../general-setting/editor/edgeless/preview";
import {
  buildPaletteEntries,
  sameColorToken,
  SchemaSettingsSection,
  type SettingFieldDescriptor,
  type SettingOption,
  type SettingSectionSpec,
  translatePaletteLabel,
  useResolvedColorScheme,
} from "./schema-renderer";

type EdgelessDefaultTheme = EditorSettingSchema["edgelessDefaultTheme"];
type ShapeSettingKey = `shape:${ShapeName}`;

const LINE_WIDTH_OPTIONS: readonly SettingOption[] = [
  LineWidth.Two,
  LineWidth.Four,
  LineWidth.Six,
  LineWidth.Eight,
  LineWidth.Ten,
  LineWidth.Twelve,
].map((w) => ({ value: String(w), label: `${w}px` }));

const TEXT_SIZE_OPTIONS: readonly SettingOption[] = edgelessTextSizeOptions.map(
  (size) => ({
    value: String(size),
    label: formatEdgelessTextSizeLabel(size),
  }),
);

const MINDMAP_STYLE_OPTIONS: readonly SettingOption[] = [1, 2, 3, 4].map(
  (s) => ({ value: String(s), label: String(s) }),
);

const NOTE_SHADOW_I18N_KEY: Record<
  NoteShadow,
  | "com.myoxus.editor.note.shadow.none"
  | "com.myoxus.editor.note.shadow.box"
  | "com.myoxus.editor.note.shadow.sticker"
  | "com.myoxus.editor.note.shadow.paper"
  | "com.myoxus.editor.note.shadow.floating"
  | "com.myoxus.editor.note.shadow.film"
> = {
  [NoteShadow.None]: "com.myoxus.editor.note.shadow.none",
  [NoteShadow.Box]: "com.myoxus.editor.note.shadow.box",
  [NoteShadow.Sticker]: "com.myoxus.editor.note.shadow.sticker",
  [NoteShadow.Paper]: "com.myoxus.editor.note.shadow.paper",
  [NoteShadow.Float]: "com.myoxus.editor.note.shadow.floating",
  [NoteShadow.Film]: "com.myoxus.editor.note.shadow.film",
};

function paletteDisplay(
  t: ReturnType<typeof useI18n>,
  palette: ReturnType<typeof buildPaletteEntries>,
  color: Color | undefined,
  defaultColor: Color,
  scheme: ReturnType<typeof useResolvedColorScheme>,
) {
  const target = color ?? defaultColor;
  const hit =
    palette.find((entry) => sameColorToken(entry.color, target)) ??
    palette.find((entry) => sameColorToken(entry.color, defaultColor)) ??
    palette.find((entry) => entry.cssValue === resolveColor(target, scheme));
  const css = hit ? hit.cssValue : resolveColor(target, scheme);
  return {
    label: hit ? translatePaletteLabel(t, hit.key) : css,
    css,
  };
}

function buildFontFamilyOptions(currentValue: string): SettingOption[] {
  const normalizedCurrent = TextUtils.getFontFamilyName(currentValue);
  const families = TextUtils.getFontFamilies();
  const options: SettingOption[] = families.map((family) => ({
    value: family,
    label: family,
  }));
  if (
    normalizedCurrent &&
    !options.some((opt) => opt.value === normalizedCurrent)
  ) {
    options.unshift({ value: normalizedCurrent, label: normalizedCurrent });
  }
  return options;
}

function SpellCheckSettings() {
  const t = useI18n();
  const spellCheckSetting = useServiceOptional(SpellCheckSettingService);
  const desktopApi = useServiceOptional(DesktopApiService);
  const spellCheck = useLiveData(spellCheckSetting?.enabled$ ?? null);
  const [restartNeeded, setRestartNeeded] = useState(false);

  if (!BUILD_CONFIG.isElectron || !spellCheckSetting) return null;

  return (
    <SettingsRow
      name={t["com.myoxus.settings.editorSettings.general.spell-check.title"]()}
      desc={
        <Stack gap="2xs">
          <span>
            {t[
              "com.myoxus.settings.editorSettings.general.spell-check.description"
            ]()}
          </span>
          {restartNeeded ? (
            <SettingsStatusText tone="warning">
              <Trans
                i18nKey="com.myoxus.settings.editorSettings.general.spell-check.restart-hint"
                components={{
                  1: (
                    <InlineActionButton
                      onClick={() => {
                        void desktopApi?.handler?.ui.restartApp();
                      }}
                    />
                  ),
                }}
              />
            </SettingsStatusText>
          ) : null}
        </Stack>
      }
    >
      <Switch
        checked={Boolean(spellCheck?.enabled)}
        onChange={(enabled) => {
          spellCheckSetting.setEnabled(enabled);
          setRestartNeeded(true);
        }}
      />
    </SettingsRow>
  );
}

function renderEndpointMarker(style: PointStyle, color: string) {
  switch (style) {
    case PointStyle.Circle:
      return (
        <Box
          style={{
            width: "0.5rem",
            height: "0.5rem",
            borderRadius: "50%",
            backgroundColor: color,
            flexShrink: 0,
          }}
        />
      );
    case PointStyle.Diamond:
      return (
        <Box
          style={{
            width: "0.5rem",
            height: "0.5rem",
            backgroundColor: color,
            transform: "rotate(45deg)",
            flexShrink: 0,
          }}
        />
      );
    case PointStyle.Triangle:
      return (
        <Box
          style={{
            width: 0,
            height: 0,
            borderTop: "0.3125rem solid transparent",
            borderBottom: "0.3125rem solid transparent",
            borderLeft: `0.5rem solid ${color}`,
            flexShrink: 0,
          }}
        />
      );
    case PointStyle.Arrow:
      return (
        <Box
          style={{
            width: "0.4375rem",
            height: "0.4375rem",
            borderTop: `2px solid ${color}`,
            borderRight: `2px solid ${color}`,
            transform: "rotate(45deg)",
            flexShrink: 0,
          }}
        />
      );
    default:
      return null;
  }
}

/**
 * Declarative cleanroom Editor Settings page driven by `EditorSettingSchema`,
 * `SchemaSettingsSection`, server-projected font catalogs, and theme-safe
 * visual `EdgelessStylePreview` stages.
 */
export const EditorSettings = () => {
  const t = useI18n();
  const editorSetting = useService(EditorSettingService).editorSetting;
  const featureFlag = useService(FeatureFlagService);
  const serverService = useServiceOptional(ServerService);
  const settings = useLiveData(editorSetting.settings$);
  const aiEnabled = useLiveData(featureFlag.flags.enable_ai.$);
  const serverFeatures = useLiveData(serverService?.server.features$ ?? null);
  const scheme = useResolvedColorScheme();

  const [pendingAiToggle, setPendingAiToggle] = useState<boolean | null>(null);
  const [currentShape, setCurrentShape] = useState<ShapeName>(ShapeType.Rect);

  const patch = <K extends keyof EditorSettingSchema>(
    key: K,
    value: Parameters<typeof editorSetting.set<K>>[1],
  ) => editorSetting.set(key, value);

  const fontWeightOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: FontWeight.Light,
        label: t["com.myoxus.editor.menu.light"](),
      },
      {
        value: FontWeight.Regular,
        label: t["com.myoxus.editor.menu.regular"](),
      },
      {
        value: FontWeight.Medium,
        label: t["com.myoxus.editor.menu.medium"](),
      },
      {
        value: FontWeight.SemiBold,
        label: t["com.myoxus.editor.menu.semibold"](),
      },
      {
        value: FontWeight.Bold,
        label: t["Bold"](),
      },
    ],
    [t],
  );

  const fontStyleOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: FontStyle.Normal,
        label: t["com.myoxus.editor.table.density.normal"](),
      },
      {
        value: FontStyle.Italic,
        label: t["com.myoxus.editor.keyboard.italic"](),
      },
    ],
    [t],
  );

  const textAlignOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: TextAlign.Left,
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.text.alignment.left"
          ](),
      },
      {
        value: TextAlign.Center,
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.text.alignment.center"
          ](),
      },
      {
        value: TextAlign.Right,
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.text.alignment.right"
          ](),
      },
    ],
    [t],
  );

  const strokeStyleOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: StrokeStyle.Solid,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.note.border.solid"](),
      },
      {
        value: StrokeStyle.Dash,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.note.border.dash"](),
      },
      {
        value: StrokeStyle.None,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.note.border.none"](),
      },
    ],
    [t],
  );

  const connectorStrokeStyleOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: StrokeStyle.Solid,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.note.border.solid"](),
      },
      {
        value: StrokeStyle.Dash,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.note.border.dash"](),
      },
    ],
    [t],
  );

  const endpointOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: PointStyle.None,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.note.border.none"](),
      },
      {
        value: PointStyle.Arrow,
        label: t["com.myoxus.editor.mermaid.option-arrow"](),
      },
      {
        value: PointStyle.Triangle,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.shape.triangle"](),
      },
      {
        value: PointStyle.Circle,
        label: t["com.myoxus.editor.mermaid.shape-circle"](),
      },
      {
        value: PointStyle.Diamond,
        label: t["com.myoxus.settings.editorSettings.edgeless.shape.diamond"](),
      },
    ],
    [t],
  );

  const connectorModeOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: String(ConnectorMode.Straight),
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.straight"
          ](),
      },
      {
        value: String(ConnectorMode.Orthogonal),
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.elbowed"
          ](),
      },
      {
        value: String(ConnectorMode.Curve),
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape.curve"
          ](),
      },
    ],
    [t],
  );

  const shapeStyleOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: ShapeStyle.General,
        label: t["com.myoxus.settings.editorSettings.edgeless.style.general"](),
      },
      {
        value: ShapeStyle.Scribbled,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.style.scribbled"](),
      },
    ],
    [t],
  );

  const shapeKindOptions = useMemo<readonly SettingOption<ShapeName>[]>(
    () => [
      {
        value: ShapeType.Rect,
        label: t["com.myoxus.settings.editorSettings.edgeless.shape.square"](),
      },
      {
        value: ShapeType.Ellipse,
        label: t["com.myoxus.settings.editorSettings.edgeless.shape.ellipse"](),
      },
      {
        value: ShapeType.Diamond,
        label: t["com.myoxus.settings.editorSettings.edgeless.shape.diamond"](),
      },
      {
        value: ShapeType.Triangle,
        label:
          t["com.myoxus.settings.editorSettings.edgeless.shape.triangle"](),
      },
      {
        value: "roundedRect",
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.shape.rounded-rectangle"
          ](),
      },
    ],
    [t],
  );

  const noteCornerOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: String(NoteCorners.None),
        label:
          t["com.myoxus.settings.editorSettings.edgeless.note.border.none"](),
      },
      { value: String(NoteCorners.Small), label: "8px" },
      { value: String(NoteCorners.Medium), label: "16px" },
      { value: String(NoteCorners.Large), label: "24px" },
      { value: String(NoteCorners.Huge), label: "32px" },
    ],
    [t],
  );

  const noteShadowOptions = useMemo<readonly SettingOption[]>(
    () =>
      NOTE_SHADOWS.map((shadow) => ({
        value: shadow,
        label: t[NOTE_SHADOW_I18N_KEY[shadow]](),
      })),
    [t],
  );

  const mindmapLayoutOptions = useMemo<readonly SettingOption[]>(
    () => [
      {
        value: "0",
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.mind-map.layout.right"
          ](),
      },
      {
        value: "1",
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.mind-map.layout.left"
          ](),
      },
      {
        value: "2",
        label:
          t[
            "com.myoxus.settings.editorSettings.edgeless.mind-map.layout.radial"
          ](),
      },
    ],
    [t],
  );

  const palettes = useMemo(
    () => ({
      note: buildPaletteEntries(
        DefaultTheme.NoteBackgroundColorPalettes,
        scheme,
        false,
      ),
      fill: buildPaletteEntries(
        DefaultTheme.FillColorShortPalettes,
        scheme,
        false,
      ),
      stroke: buildPaletteEntries(
        DefaultTheme.StrokeColorShortPalettes,
        scheme,
        false,
      ),
      shapeText: buildPaletteEntries(
        DefaultTheme.ShapeTextColorShortPalettes,
        scheme,
        true,
      ),
      frame: buildPaletteEntries(
        [
          { key: "Transparent", value: DefaultTheme.transparent },
          ...DefaultTheme.FillColorShortPalettes.filter(
            (entry) => !sameColorToken(entry.value, DefaultTheme.transparent),
          ),
        ],
        scheme,
        false,
      ),
    }),
    [scheme],
  );

  if (!settings) return null;

  const showAiToggle = Boolean(serverFeatures?.copilot);

  const generalSection: SettingSectionSpec = {
    id: "general",
    testId: "editor-settings-section-general",
    title: t["com.myoxus.settings.editorSettings.general"](),
    fields: [
      {
        kind: "custom",
        id: "font-size",
        render: () => (
          <SettingsRow
            name={t[
              "com.myoxus.settings.editorSettings.general.font-size.title"
            ]()}
            desc={t[
              "com.myoxus.settings.editorSettings.general.font-size.description"
            ]()}
          >
            <SettingsControlGroup>
              <EditorReadingSizeSelect />
            </SettingsControlGroup>
          </SettingsRow>
        ),
      },
      {
        kind: "select",
        id: "new-doc-default-mode",
        testId: "new-doc-default-mode-trigger",
        label:
          t[
            "com.myoxus.settings.editorSettings.general.default-new-doc.title"
          ](),
        description:
          t[
            "com.myoxus.settings.editorSettings.general.default-new-doc.description"
          ](),
        value: settings.newDocDefaultMode,
        options: [
          {
            value: "page",
            label: t["Page"](),
            testId: "page-mode-trigger",
          },
          {
            value: "edgeless",
            label: t["Edgeless"](),
            testId: "edgeless-mode-trigger",
          },
          {
            value: "ask",
            label: t["com.myoxus.settings.editorSettings.ask-me-every-time"](),
            testId: "ask-every-time-trigger",
          },
        ],
        onChange: (val) =>
          patch(
            "newDocDefaultMode",
            val as EditorSettingSchema["newDocDefaultMode"],
          ),
      },
      {
        kind: "select",
        id: "hover-preview-mode",
        testId: "hover-preview-mode-trigger",
        label:
          t["com.myoxus.settings.editorSettings.general.hover-preview.title"](),
        description:
          t[
            "com.myoxus.settings.editorSettings.general.hover-preview.description"
          ](),
        value: settings.hoverPreviewMode,
        options: [
          {
            value: "always",
            label:
              t[
                "com.myoxus.settings.editorSettings.general.hover-preview.always"
              ](),
            testId: "hover-preview-always-trigger",
          },
          {
            value: "mod-key",
            label:
              t[
                "com.myoxus.settings.editorSettings.general.hover-preview.mod-key"
              ](),
            testId: "hover-preview-mod-key-trigger",
          },
          {
            value: "off",
            label:
              t[
                "com.myoxus.settings.editorSettings.general.hover-preview.off"
              ](),
            testId: "hover-preview-off-trigger",
          },
        ],
        onChange: (val) =>
          patch(
            "hoverPreviewMode",
            val as EditorSettingSchema["hoverPreviewMode"],
          ),
      },
      ...(showAiToggle
        ? [
            {
              kind: "switch" as const,
              id: "enable-ai",
              label: t["com.myoxus.settings.editorSettings.general.ai.title"](),
              description:
                t[
                  "com.myoxus.settings.editorSettings.general.ai.description"
                ](),
              checked: Boolean(aiEnabled),
              onChange: (checked: boolean) => setPendingAiToggle(checked),
            },
          ]
        : []),
      ...(BUILD_CONFIG.isElectron
        ? [
            {
              kind: "custom" as const,
              id: "spell-check",
              render: () => <SpellCheckSettings />,
            },
          ]
        : []),
      ...(environment.isLinux
        ? [
            {
              kind: "switch",
              id: "middle-click-paste",
              label:
                t[
                  "com.myoxus.settings.editorSettings.general.middle-click-paste.title"
                ](),
              description:
                t[
                  "com.myoxus.settings.editorSettings.general.middle-click-paste.description"
                ](),
              checked: settings.enableMiddleClickPaste,
              onChange: (checked: boolean) =>
                patch("enableMiddleClickPaste", checked),
            } satisfies SettingFieldDescriptor,
          ]
        : []),
    ],
  };

  const edgelessGeneralSection: SettingSectionSpec = {
    id: "edgeless-general",
    testId: "editor-settings-section-edgeless-general",
    title: t["com.myoxus.settings.editorSettings.edgeless"](),
    fields: [
      {
        kind: "switch",
        id: "scroll-zoom",
        label:
          t[
            "com.myoxus.settings.editorSettings.page.edgeless-scroll-wheel-zoom.title"
          ](),
        description:
          t[
            "com.myoxus.settings.editorSettings.page.edgeless-scroll-wheel-zoom.description"
          ](),
        checked: settings.edgelessScrollZoom,
        onChange: (checked) => patch("edgelessScrollZoom", checked),
      },
      {
        kind: "select",
        id: "edgeless-default-theme",
        label:
          t[
            "com.myoxus.settings.editorSettings.page.edgeless-default-theme.title"
          ](),
        description:
          t[
            "com.myoxus.settings.editorSettings.page.edgeless-default-theme.description"
          ](),
        value: settings.edgelessDefaultTheme,
        options: [
          {
            value: "specified",
            label:
              t[
                "com.myoxus.settings.editorSettings.page.edgeless-default-theme.specified"
              ](),
          },
          { value: "auto", label: t["com.myoxus.themeSettings.auto"]() },
          { value: "light", label: t["com.myoxus.themeSettings.light"]() },
          { value: "dark", label: t["com.myoxus.themeSettings.dark"]() },
        ],
        onChange: (val) =>
          patch("edgelessDefaultTheme", val as EdgelessDefaultTheme),
      },
    ],
  };

  const note = settings["myoxus:note"];
  const edgelessText = settings["myoxus:edgeless-text"];
  const shapeKey: ShapeSettingKey = `shape:${currentShape}`;
  const shape = settings[shapeKey];
  const frame = settings["myoxus:frame"];
  const connector = settings.connector;
  const brush = settings.brush;
  const mindmap = settings.mindmap;

  const noteColor = paletteDisplay(
    t,
    palettes.note,
    note.background,
    DefaultTheme.noteBackgrounColor,
    scheme,
  );
  const textColor = paletteDisplay(
    t,
    palettes.stroke,
    edgelessText.color,
    DefaultTheme.textColor,
    scheme,
  );
  const shapeFill = paletteDisplay(
    t,
    palettes.fill,
    shape.fillColor,
    DefaultTheme.shapeFillColor,
    scheme,
  );
  const shapeStroke = paletteDisplay(
    t,
    palettes.stroke,
    shape.strokeColor,
    DefaultTheme.shapeStrokeColor,
    scheme,
  );
  const shapeTextColor = paletteDisplay(
    t,
    palettes.shapeText,
    shape.color,
    DefaultTheme.shapeTextColor,
    scheme,
  );
  const frameColor = paletteDisplay(
    t,
    palettes.frame,
    frame.background,
    DefaultTheme.transparent,
    scheme,
  );
  const connColor = paletteDisplay(
    t,
    palettes.stroke,
    connector.stroke,
    DefaultTheme.connectorColor,
    scheme,
  );
  const connLabelColor = paletteDisplay(
    t,
    palettes.stroke,
    connector.labelStyle.color,
    DefaultTheme.textColor,
    scheme,
  );
  const brushColor = paletteDisplay(
    t,
    palettes.stroke,
    brush.color,
    DefaultTheme.black,
    scheme,
  );

  const normalizedEdgelessTextFont = TextUtils.getFontFamilyName(
    edgelessText.fontFamily,
  );
  const normalizedShapeFont = TextUtils.getFontFamilyName(shape.fontFamily);
  const normalizedConnectorFont = TextUtils.getFontFamilyName(
    connector.labelStyle.fontFamily,
  );

  const edgelessTextFonts = buildFontFamilyOptions(edgelessText.fontFamily);
  const shapeFonts = buildFontFamilyOptions(shape.fontFamily);
  const connectorFonts = buildFontFamilyOptions(
    connector.labelStyle.fontFamily,
  );

  const strokeLabelFor = (style: StrokeStyle) =>
    strokeStyleOptions.find((o) => o.value === style)?.label ?? style;
  const alignLabelFor = (align: TextAlign) =>
    textAlignOptions.find((o) => o.value === align)?.label ?? align;
  const endpointLabelFor = (ep: PointStyle) =>
    endpointOptions.find((o) => o.value === ep)?.label ?? ep;
  const shapeStyleLabelFor = (style: ShapeStyle) =>
    shapeStyleOptions.find((o) => o.value === style)?.label ?? style;
  const mindmapLayoutLabel =
    mindmapLayoutOptions.find((o) => o.value === String(mindmap.layoutType))
      ?.label ?? mindmapLayoutOptions[0]?.label;

  const isTransparentFill = sameColorToken(
    shape.fillColor,
    DefaultTheme.transparent,
  );
  const shapeRadius =
    currentShape === ShapeType.Ellipse
      ? "50%"
      : currentShape === "roundedRect"
        ? "var(--mantine-radius-xl)"
        : "2px";

  const edgelessToolSections: readonly SettingSectionSpec[] = [
    {
      id: "edgeless-note",
      testId: "editor-settings-section-edgeless-note",
      title: t["com.myoxus.settings.editorSettings.edgeless.note"](),
      preview: (
        <EdgelessStylePreview
          visual={
            <Box
              p="sm"
              style={{
                backgroundColor: noteColor.css,
                border:
                  note.edgeless.style.borderStyle === StrokeStyle.None
                    ? `1px solid ${cssVar("borderColor")}`
                    : `${Math.min(note.edgeless.style.borderSize, 4)}px ${note.edgeless.style.borderStyle === StrokeStyle.Dash ? "dashed" : "solid"} ${cssVar("borderColor")}`,
                borderRadius: `${note.edgeless.style.borderRadius}px`,
                boxShadow: note.edgeless.style.shadowType
                  ? `var(${note.edgeless.style.shadowType})`
                  : "none",
                maxWidth: "18rem",
                width: "100%",
              }}
            >
              <Stack gap="2xs">
                <MyoxusText typographySlot="body-small" tone="primary">
                  {t[
                    "com.myoxus.settings.editorSettings.edgeless.preview.note.headline"
                  ]()}
                </MyoxusText>
                <MyoxusText typographySlot="caption" tone="secondary">
                  {t[
                    "com.myoxus.settings.editorSettings.edgeless.preview.note.body1"
                  ]()}
                </MyoxusText>
                <MyoxusText typographySlot="caption" tone="secondary">
                  {t[
                    "com.myoxus.settings.editorSettings.edgeless.preview.note.body2"
                  ]()}
                </MyoxusText>
              </Stack>
            </Box>
          }
          items={[
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.note.background"
                ](),
              value: noteColor.label,
              color: noteColor.css,
            },
            {
              label:
                t["com.myoxus.settings.editorSettings.edgeless.note.border"](),
              value: strokeLabelFor(note.edgeless.style.borderStyle),
            },
            {
              label:
                t["com.myoxus.settings.editorSettings.edgeless.note.corners"](),
              value:
                note.edgeless.style.borderRadius === NoteCorners.None
                  ? t[
                      "com.myoxus.settings.editorSettings.edgeless.note.border.none"
                    ]()
                  : `${note.edgeless.style.borderRadius}px`,
            },
          ]}
        />
      ),
      fields: [
        {
          kind: "color-swatch",
          id: "note-bg",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.note.background"](),
          current: note.background,
          defaultColor: DefaultTheme.noteBackgrounColor,
          palette: palettes.note,
          onChange: (color) => patch("myoxus:note", { background: color }),
        },
        {
          kind: "segmented",
          id: "note-border-style",
          label: t["com.myoxus.settings.editorSettings.edgeless.note.border"](),
          value: note.edgeless.style.borderStyle,
          options: strokeStyleOptions,
          onChange: (val) =>
            patch("myoxus:note", {
              edgeless: { style: { borderStyle: val as StrokeStyle } },
            }),
        },
        {
          kind: "select",
          id: "note-border-size",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.note.border-thickness"
            ](),
          disabled: note.edgeless.style.borderStyle === StrokeStyle.None,
          value: String(note.edgeless.style.borderSize),
          options: LINE_WIDTH_OPTIONS,
          onChange: (val) =>
            patch("myoxus:note", {
              edgeless: { style: { borderSize: Number(val) as LineWidth } },
            }),
        },
        {
          kind: "select",
          id: "note-corners",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.note.corners"](),
          value: String(note.edgeless.style.borderRadius),
          options: noteCornerOptions,
          onChange: (val) =>
            patch("myoxus:note", {
              edgeless: { style: { borderRadius: Number(val) as NoteCorners } },
            }),
        },
        {
          kind: "select",
          id: "note-shadow",
          label: t["com.myoxus.settings.editorSettings.edgeless.note.shadow"](),
          value: note.edgeless.style.shadowType,
          options: noteShadowOptions,
          onChange: (val) =>
            patch("myoxus:note", {
              edgeless: { style: { shadowType: val as NoteShadow } },
            }),
        },
      ],
    },
    {
      id: "edgeless-text",
      testId: "editor-settings-section-edgeless-text",
      title: t["com.myoxus.settings.editorSettings.edgeless.text"](),
      preview: (
        <EdgelessStylePreview
          visual={
            <Box
              w="100%"
              style={{
                color: textColor.css,
                fontFamily: TextUtils.wrapFontFamily(
                  normalizedEdgelessTextFont,
                ),
                fontStyle: edgelessText.fontStyle,
                fontWeight: edgelessText.fontWeight,
                maxWidth: "20rem",
                textAlign: edgelessText.textAlign,
              }}
            >
              <div>
                {t[
                  "com.myoxus.settings.editorSettings.edgeless.preview.text.to-shape"
                ]()}
              </div>
              <div>
                {t[
                  "com.myoxus.settings.editorSettings.edgeless.preview.text.not-to-adopt"
                ]()}
              </div>
            </Box>
          }
          items={[
            {
              label:
                t["com.myoxus.settings.editorSettings.edgeless.text.color"](),
              value: textColor.label,
              color: textColor.css,
            },
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.text.font-family"
                ](),
              value:
                edgelessTextFonts.find(
                  (f) => f.value === normalizedEdgelessTextFont,
                )?.label ?? normalizedEdgelessTextFont,
            },
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.text.alignment"
                ](),
              value: alignLabelFor(edgelessText.textAlign),
            },
          ]}
        />
      ),
      fields: [
        {
          kind: "color-swatch",
          id: "text-color",
          label: t["com.myoxus.settings.editorSettings.edgeless.text.color"](),
          current: edgelessText.color,
          defaultColor: DefaultTheme.textColor,
          palette: palettes.stroke,
          onChange: (color) => patch("myoxus:edgeless-text", { color }),
        },
        {
          kind: "select",
          id: "text-font",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-family"](),
          value: normalizedEdgelessTextFont,
          options: edgelessTextFonts,
          onChange: (val) => patch("myoxus:edgeless-text", { fontFamily: val }),
        },
        {
          kind: "segmented",
          id: "text-style",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-style"](),
          value: edgelessText.fontStyle,
          options: fontStyleOptions,
          onChange: (val) =>
            patch("myoxus:edgeless-text", { fontStyle: val as FontStyle }),
        },
        {
          kind: "select",
          id: "text-weight",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-weight"](),
          value: edgelessText.fontWeight,
          options: fontWeightOptions,
          onChange: (val) =>
            patch("myoxus:edgeless-text", { fontWeight: val as FontWeight }),
        },
        {
          kind: "segmented",
          id: "text-align",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.alignment"](),
          value: edgelessText.textAlign,
          options: textAlignOptions,
          onChange: (val) =>
            patch("myoxus:edgeless-text", { textAlign: val as TextAlign }),
        },
      ],
    },
    {
      id: "edgeless-shape",
      testId: "editor-settings-section-edgeless-shape",
      title: t["com.myoxus.settings.editorSettings.edgeless.shape"](),
      preview: (
        <Stack gap="sm">
          <SettingsInlineControl wrap>
            <RadioGroup
              block
              items={shapeKindOptions.map((opt) => ({
                value: opt.value,
                label: opt.label,
              }))}
              value={currentShape}
              onChange={(val) => setCurrentShape(val as ShapeName)}
            />
          </SettingsInlineControl>
          <EdgelessStylePreview
            visual={
              <Box
                style={{
                  alignItems: "center",
                  backgroundColor: isTransparentFill
                    ? cssVar("backgroundPrimaryColor")
                    : shapeFill.css,
                  border:
                    shape.strokeStyle === StrokeStyle.None
                      ? "none"
                      : `${Math.min(shape.strokeWidth, 4)}px ${shape.strokeStyle === StrokeStyle.Dash ? "dashed" : "solid"} ${shapeStroke.css}`,
                  borderRadius: shapeRadius,
                  clipPath:
                    currentShape === ShapeType.Triangle
                      ? "polygon(50% 6%, 96% 94%, 4% 94%)"
                      : currentShape === ShapeType.Diamond
                        ? "polygon(50% 0%, 100% 50%, 50% 100%, 0% 50%)"
                        : undefined,
                  color: shapeTextColor.css,
                  display: "flex",
                  fontFamily: TextUtils.wrapFontFamily(normalizedShapeFont),
                  fontSize: `${Math.min(Math.max(shape.fontSize, 12), 20)}px`,
                  fontStyle: shape.fontStyle,
                  fontWeight: shape.fontWeight,
                  justifyContent:
                    shape.textAlign === TextAlign.Left
                      ? "flex-start"
                      : shape.textAlign === TextAlign.Right
                        ? "flex-end"
                        : "center",
                  minHeight: "4.5rem",
                  padding: "0.75rem 1.25rem",
                  textAlign: shape.textAlign,
                  width: "12rem",
                }}
              >
                {t[
                  "com.myoxus.settings.editorSettings.edgeless.preview.shape.title"
                ]()}
              </Box>
            }
            items={[
              {
                label:
                  t[
                    "com.myoxus.settings.editorSettings.edgeless.shape.fill-color"
                  ](),
                value: shapeFill.label,
                color: shapeFill.css,
              },
              {
                label:
                  t[
                    "com.myoxus.settings.editorSettings.edgeless.shape.border-color"
                  ](),
                value: shapeStroke.label,
                color: shapeStroke.css,
              },
              {
                label: t["com.myoxus.settings.editorSettings.edgeless.style"](),
                value: shapeStyleLabelFor(shape.shapeStyle),
              },
            ]}
          />
        </Stack>
      ),
      fields: [
        {
          kind: "segmented",
          id: "shape-style",
          label: t["com.myoxus.settings.editorSettings.edgeless.style"](),
          value: shape.shapeStyle,
          options: shapeStyleOptions,
          onChange: (val) => patch(shapeKey, { shapeStyle: val as ShapeStyle }),
        },
        {
          kind: "color-swatch",
          id: "shape-fill",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.shape.fill-color"](),
          current: shape.fillColor,
          defaultColor: DefaultTheme.shapeFillColor,
          palette: palettes.fill,
          onChange: (fillColor) => patch(shapeKey, { fillColor }),
        },
        {
          kind: "color-swatch",
          id: "shape-stroke",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.shape.border-color"
            ](),
          current: shape.strokeColor,
          defaultColor: DefaultTheme.shapeStrokeColor,
          palette: palettes.stroke,
          onChange: (strokeColor) => patch(shapeKey, { strokeColor }),
        },
        {
          kind: "segmented",
          id: "shape-stroke-style",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.shape.border-style"
            ](),
          value: shape.strokeStyle,
          options: strokeStyleOptions,
          onChange: (val) =>
            patch(shapeKey, { strokeStyle: val as StrokeStyle }),
        },
        {
          kind: "select",
          id: "shape-stroke-width",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.shape.border-thickness"
            ](),
          disabled: shape.strokeStyle === StrokeStyle.None,
          value: String(shape.strokeWidth),
          options: LINE_WIDTH_OPTIONS,
          onChange: (val) => patch(shapeKey, { strokeWidth: Number(val) }),
        },
        {
          kind: "color-swatch",
          id: "shape-text-color",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.shape.text-color"](),
          current: shape.color,
          defaultColor: DefaultTheme.shapeTextColor,
          palette: palettes.shapeText,
          onChange: (color) => patch(shapeKey, { color }),
        },
        {
          kind: "select",
          id: "shape-font-family",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-family"](),
          value: normalizedShapeFont,
          options: shapeFonts,
          onChange: (val) => patch(shapeKey, { fontFamily: val }),
        },
        {
          kind: "select",
          id: "shape-font-size",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.shape.font-size"](),
          value: String(shape.fontSize),
          options: TEXT_SIZE_OPTIONS,
          onChange: (val) => patch(shapeKey, { fontSize: Number(val) }),
        },
        {
          kind: "segmented",
          id: "shape-font-style",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-style"](),
          value: shape.fontStyle,
          options: fontStyleOptions,
          onChange: (val) => patch(shapeKey, { fontStyle: val as FontStyle }),
        },
        {
          kind: "select",
          id: "shape-font-weight",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-weight"](),
          value: shape.fontWeight,
          options: fontWeightOptions,
          onChange: (val) => patch(shapeKey, { fontWeight: val as FontWeight }),
        },
        {
          kind: "segmented",
          id: "shape-text-align",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.shape.text-alignment"
            ](),
          value: shape.textAlign,
          options: textAlignOptions,
          onChange: (val) => patch(shapeKey, { textAlign: val as TextAlign }),
        },
      ],
    },
    {
      id: "edgeless-frame",
      testId: "editor-settings-section-edgeless-frame",
      title: t["com.myoxus.settings.editorSettings.edgeless.frame"](),
      preview: (
        <EdgelessStylePreview
          visual={
            <Stack gap="2xs" w="100%" style={{ maxWidth: "18rem" }}>
              <MyoxusText typographySlot="caption" tone="secondary">
                {t[
                  "com.myoxus.settings.editorSettings.edgeless.preview.common.frame"
                ]()}
              </MyoxusText>
              <Box
                p="md"
                style={{
                  backgroundColor: frameColor.css,
                  border: `1px solid ${cssVar("borderColor")}`,
                  borderRadius: "var(--mantine-radius-sm)",
                }}
              >
                <MyoxusText typographySlot="body-small" tone="primary">
                  {t[
                    "com.myoxus.settings.editorSettings.edgeless.preview.frame.title"
                  ]()}
                </MyoxusText>
              </Box>
            </Stack>
          }
          items={[
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.frame.background"
                ](),
              value: frameColor.label,
              color: frameColor.css,
            },
          ]}
        />
      ),
      fields: [
        {
          kind: "color-swatch",
          id: "frame-bg",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.frame.background"](),
          current: frame.background,
          defaultColor: DefaultTheme.transparent,
          palette: palettes.frame,
          onChange: (background) => patch("myoxus:frame", { background }),
        },
      ],
    },
    {
      id: "edgeless-connector",
      testId: "editor-settings-section-edgeless-connector",
      title: t["com.myoxus.settings.editorSettings.edgeless.connecter"](),
      preview: (
        <EdgelessStylePreview
          visual={
            <Group
              align="center"
              gap="xs"
              w="100%"
              wrap="nowrap"
              style={{ maxWidth: "22rem" }}
            >
              <Box
                style={{
                  width: "1.75rem",
                  height: "1.375rem",
                  borderRadius: "var(--mantine-radius-xs)",
                  border: `1px solid ${cssVar("borderColor")}`,
                  backgroundColor: cssVar("backgroundPrimaryColor"),
                  flexShrink: 0,
                }}
              />
              {renderEndpointMarker(
                connector.frontEndpointStyle,
                connColor.css,
              )}
              <Box
                style={{
                  alignItems: "center",
                  display: "flex",
                  flex: "1 1 auto",
                  justifyContent: "center",
                  position: "relative",
                }}
              >
                <Box
                  style={{
                    borderTop: `${Math.min(connector.strokeWidth, 4)}px ${connector.strokeStyle === StrokeStyle.Dash ? "dashed" : "solid"} ${connColor.css}`,
                    left: 0,
                    position: "absolute",
                    right: 0,
                    top: "50%",
                  }}
                />
                <Box
                  px="xs"
                  py={2}
                  style={{
                    backgroundColor: cssVar("backgroundPrimaryColor"),
                    borderRadius: "var(--mantine-radius-xs)",
                    color: connLabelColor.css,
                    fontFamily: TextUtils.wrapFontFamily(
                      normalizedConnectorFont,
                    ),
                    fontSize: `${Math.min(Math.max(connector.labelStyle.fontSize, 12), 18)}px`,
                    fontStyle: connector.labelStyle.fontStyle,
                    fontWeight: connector.labelStyle.fontWeight,
                    position: "relative",
                    textAlign: connector.labelStyle.textAlign,
                  }}
                >
                  {t[
                    "com.myoxus.settings.editorSettings.edgeless.preview.connector.label"
                  ]()}
                </Box>
              </Box>
              {renderEndpointMarker(connector.rearEndpointStyle, connColor.css)}
              <Box
                style={{
                  width: "1.75rem",
                  height: "1.375rem",
                  borderRadius: "var(--mantine-radius-xs)",
                  border: `1px solid ${cssVar("borderColor")}`,
                  backgroundColor: cssVar("backgroundPrimaryColor"),
                  flexShrink: 0,
                }}
              />
            </Group>
          }
          items={[
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.connecter.color"
                ](),
              value: connColor.label,
              color: connColor.css,
            },
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.connecter.border-thickness"
                ](),
              value: `${connector.strokeWidth}px`,
            },
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.connecter.start-endpoint"
                ](),
              value: endpointLabelFor(connector.frontEndpointStyle),
            },
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.connecter.end-endpoint"
                ](),
              value: endpointLabelFor(connector.rearEndpointStyle),
            },
          ]}
        />
      ),
      fields: [
        {
          kind: "color-swatch",
          id: "conn-stroke",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.connecter.color"](),
          current: connector.stroke,
          defaultColor: DefaultTheme.connectorColor,
          palette: palettes.stroke,
          onChange: (stroke) => patch("connector", { stroke }),
        },
        {
          kind: "segmented",
          id: "conn-style",
          label: t["com.myoxus.settings.editorSettings.edgeless.style"](),
          value: connector.rough ? ShapeStyle.Scribbled : ShapeStyle.General,
          options: shapeStyleOptions,
          onChange: (val) =>
            patch("connector", { rough: val === ShapeStyle.Scribbled }),
        },
        {
          kind: "segmented",
          id: "conn-mode",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape"
            ](),
          value: String(connector.mode),
          options: connectorModeOptions,
          onChange: (val) =>
            patch("connector", { mode: Number(val) as ConnectorMode }),
        },
        {
          kind: "segmented",
          id: "conn-stroke-style",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.connecter.border-style"
            ](),
          value:
            connector.strokeStyle === StrokeStyle.Dash
              ? StrokeStyle.Dash
              : StrokeStyle.Solid,
          options: connectorStrokeStyleOptions,
          onChange: (val) =>
            patch("connector", {
              strokeStyle:
                val === StrokeStyle.Dash ? StrokeStyle.Dash : StrokeStyle.Solid,
            }),
        },
        {
          kind: "select",
          id: "conn-stroke-width",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.connecter.border-thickness"
            ](),
          value: String(connector.strokeWidth),
          options: LINE_WIDTH_OPTIONS,
          onChange: (val) =>
            patch("connector", { strokeWidth: Number(val) as LineWidth }),
        },
        {
          kind: "select",
          id: "conn-front",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.connecter.start-endpoint"
            ](),
          value: connector.frontEndpointStyle,
          options: endpointOptions,
          onChange: (val) =>
            patch("connector", { frontEndpointStyle: val as PointStyle }),
        },
        {
          kind: "select",
          id: "conn-rear",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.connecter.end-endpoint"
            ](),
          value: connector.rearEndpointStyle,
          options: endpointOptions,
          onChange: (val) =>
            patch("connector", { rearEndpointStyle: val as PointStyle }),
        },
        {
          kind: "color-swatch",
          id: "conn-label-color",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.shape.text-color"](),
          current: connector.labelStyle.color,
          defaultColor: DefaultTheme.textColor,
          palette: palettes.stroke,
          onChange: (color) =>
            patch("connector", {
              labelStyle: { ...connector.labelStyle, color },
            }),
        },
        {
          kind: "select",
          id: "conn-label-font",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-family"](),
          value: normalizedConnectorFont,
          options: connectorFonts,
          onChange: (fontFamily) =>
            patch("connector", {
              labelStyle: { ...connector.labelStyle, fontFamily },
            }),
        },
        {
          kind: "select",
          id: "conn-label-size",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.shape.font-size"](),
          value: String(connector.labelStyle.fontSize),
          options: TEXT_SIZE_OPTIONS,
          onChange: (val) =>
            patch("connector", {
              labelStyle: { ...connector.labelStyle, fontSize: Number(val) },
            }),
        },
        {
          kind: "segmented",
          id: "conn-label-style",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-style"](),
          value: connector.labelStyle.fontStyle,
          options: fontStyleOptions,
          onChange: (val) =>
            patch("connector", {
              labelStyle: {
                ...connector.labelStyle,
                fontStyle: val as FontStyle,
              },
            }),
        },
        {
          kind: "select",
          id: "conn-label-weight",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.text.font-weight"](),
          value: connector.labelStyle.fontWeight,
          options: fontWeightOptions,
          onChange: (val) =>
            patch("connector", {
              labelStyle: {
                ...connector.labelStyle,
                fontWeight: val as FontWeight,
              },
            }),
        },
        {
          kind: "segmented",
          id: "conn-label-align",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.shape.text-alignment"
            ](),
          value: connector.labelStyle.textAlign,
          options: textAlignOptions,
          onChange: (val) =>
            patch("connector", {
              labelStyle: {
                ...connector.labelStyle,
                textAlign: val as TextAlign,
              },
            }),
        },
      ],
    },
    {
      id: "edgeless-pen",
      testId: "editor-settings-section-edgeless-pen",
      title: t["com.myoxus.settings.editorSettings.edgeless.pen"](),
      preview: (
        <EdgelessStylePreview
          visual={
            <Box
              w="100%"
              style={{
                backgroundColor: brushColor.css,
                borderRadius: "var(--mantine-radius-xl)",
                height: `${Math.min(Math.max(brush.lineWidth, 2), 12)}px`,
                maxWidth: "16rem",
              }}
            />
          }
          items={[
            {
              label:
                t["com.myoxus.settings.editorSettings.edgeless.pen.color"](),
              value: brushColor.label,
              color: brushColor.css,
            },
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.pen.thickness"
                ](),
              value: `${brush.lineWidth}px`,
            },
          ]}
        />
      ),
      fields: [
        {
          kind: "color-swatch",
          id: "brush-color",
          label: t["com.myoxus.settings.editorSettings.edgeless.pen.color"](),
          current: brush.color,
          defaultColor: DefaultTheme.black,
          palette: palettes.stroke,
          onChange: (color) => patch("brush", { color }),
        },
        {
          kind: "select",
          id: "brush-width",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.pen.thickness"](),
          value: String(brush.lineWidth),
          options: LINE_WIDTH_OPTIONS,
          onChange: (val) =>
            patch("brush", { lineWidth: Number(val) as LineWidth }),
        },
      ],
    },
    {
      id: "edgeless-mind-map",
      testId: "editor-settings-section-edgeless-mind-map",
      title: t["com.myoxus.settings.editorSettings.edgeless.mind-map"](),
      preview: (
        <EdgelessStylePreview
          visual={
            <Group
              align="center"
              gap="sm"
              wrap="nowrap"
              style={{
                flexDirection: mindmap.layoutType === 1 ? "row-reverse" : "row",
              }}
            >
              {mindmap.layoutType === 2 ? (
                <Box
                  px="xs"
                  py="0.25rem"
                  style={{
                    backgroundColor: cssVar("backgroundPrimaryColor"),
                    border: `1px solid ${cssVar("borderColor")}`,
                    borderRadius: "var(--mantine-radius-sm)",
                  }}
                >
                  <MyoxusText typographySlot="caption" tone="secondary">
                    {t[
                      "com.myoxus.settings.editorSettings.edgeless.preview.mindmap.text"
                    ]()}
                  </MyoxusText>
                </Box>
              ) : null}
              <Box
                px="sm"
                py="0.375rem"
                style={{
                  backgroundColor: cssVar("backgroundPrimaryColor"),
                  border: `2px solid ${cssVar("primaryColor")}`,
                  borderRadius:
                    mindmap.style === 2
                      ? "var(--mantine-radius-xl)"
                      : "var(--mantine-radius-sm)",
                }}
              >
                <MyoxusText typographySlot="body-small" tone="primary">
                  {t[
                    "com.myoxus.settings.editorSettings.edgeless.preview.mindmap.title"
                  ]()}
                </MyoxusText>
              </Box>
              <Stack gap="2xs">
                <Box
                  px="xs"
                  py={2}
                  style={{
                    backgroundColor: cssVar("backgroundPrimaryColor"),
                    border: `1px solid ${cssVar("borderColor")}`,
                    borderRadius: "var(--mantine-radius-sm)",
                  }}
                >
                  <MyoxusText typographySlot="caption" tone="secondary">
                    {t[
                      "com.myoxus.settings.editorSettings.edgeless.preview.mindmap.text"
                    ]()}
                  </MyoxusText>
                </Box>
                <Box
                  px="xs"
                  py={2}
                  style={{
                    backgroundColor: cssVar("backgroundPrimaryColor"),
                    border: `1px solid ${cssVar("borderColor")}`,
                    borderRadius: "var(--mantine-radius-sm)",
                  }}
                >
                  <MyoxusText typographySlot="caption" tone="secondary">
                    {t[
                      "com.myoxus.settings.editorSettings.edgeless.preview.mindmap.text"
                    ]()}
                  </MyoxusText>
                </Box>
              </Stack>
            </Group>
          }
          items={[
            {
              label:
                t[
                  "com.myoxus.settings.editorSettings.edgeless.mind-map.layout"
                ](),
              value: mindmapLayoutLabel,
            },
            {
              label: t["com.myoxus.settings.editorSettings.edgeless.style"](),
              value: String(mindmap.style),
            },
          ]}
        />
      ),
      fields: [
        {
          kind: "segmented",
          id: "mindmap-layout",
          label:
            t["com.myoxus.settings.editorSettings.edgeless.mind-map.layout"](),
          value: String(mindmap.layoutType),
          options: mindmapLayoutOptions,
          onChange: (val) =>
            patch("mindmap", { layoutType: Number(val) as 0 | 1 | 2 }),
        },
        {
          kind: "segmented",
          id: "mindmap-style",
          label: t["com.myoxus.settings.editorSettings.edgeless.style"](),
          value: String(mindmap.style),
          options: MINDMAP_STYLE_OPTIONS,
          onChange: (val) =>
            patch("mindmap", { style: Number(val) as 1 | 2 | 3 | 4 }),
        },
      ],
    },
  ];

  return (
    <SettingsPage
      title={t["com.myoxus.settings.editorSettings.title"]()}
      subtitle={t["com.myoxus.settings.editorSettings.subtitle"]()}
    >
      <SchemaSettingsSection section={generalSection} />

      <SettingsSection
        title={t["com.myoxus.settings.editorSettings.page.full-width.title"]()}
        description={t[
          "com.myoxus.settings.editorSettings.page.full-width.description"
        ]()}
        testId="editor-settings-section-page"
      >
        <SettingsRow
          name={t[
            "com.myoxus.settings.editorSettings.page.default-page-width.title"
          ]()}
          desc={t[
            "com.myoxus.settings.editorSettings.page.default-page-width.description"
          ]()}
        >
          <SettingsControlGroup>
            <RadioGroup
              block
              items={[
                {
                  value: "standard",
                  label:
                    t[
                      "com.myoxus.settings.editorSettings.page.default-page-width.standard"
                    ](),
                  testId: "standard-width-trigger",
                },
                {
                  value: "full",
                  label:
                    t[
                      "com.myoxus.settings.editorSettings.page.default-page-width.full-width"
                    ](),
                  testId: "full-width-trigger",
                },
              ]}
              value={settings.fullWidthLayout ? "full" : "standard"}
              onChange={(val) => patch("fullWidthLayout", val === "full")}
            />
          </SettingsControlGroup>
        </SettingsRow>
      </SettingsSection>

      <SchemaSettingsSection section={edgelessGeneralSection} />

      {edgelessToolSections.map((section) => (
        <SchemaSettingsSection key={section.id} section={section} />
      ))}

      <ConfirmModal
        open={pendingAiToggle !== null}
        title={
          pendingAiToggle
            ? t["com.myoxus.settings.editorSettings.general.ai.enable.title"]()
            : t["com.myoxus.settings.editorSettings.general.ai.disable.title"]()
        }
        description={
          pendingAiToggle
            ? t[
                "com.myoxus.settings.editorSettings.general.ai.enable.description"
              ]()
            : t[
                "com.myoxus.settings.editorSettings.general.ai.disable.description"
              ]()
        }
        confirmText={
          pendingAiToggle
            ? t[
                "com.myoxus.settings.editorSettings.general.ai.enable.confirm"
              ]()
            : t[
                "com.myoxus.settings.editorSettings.general.ai.disable.confirm"
              ]()
        }
        cancelText={t["Cancel"]()}
        confirmButtonOptions={{
          variant: pendingAiToggle ? "primary" : "error",
        }}
        onConfirm={() => {
          if (pendingAiToggle !== null) {
            featureFlag.flags.enable_ai.set(pendingAiToggle);
          }
          setPendingAiToggle(null);
        }}
        onCancel={() => setPendingAiToggle(null)}
      />
    </SettingsPage>
  );
};
