// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type EditorSettingSchema,
  EditorSettingService,
  edgelessTextSizeOptions,
  formatEdgelessTextSizeLabel,
} from "@myoxus/core/modules/editor-setting";
import { FeatureFlagService } from "@myoxus/core/modules/feature-flag";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Button,
  ConfirmModal,
  Group,
  MyoxusText,
  SettingsPage,
  SettingsRow,
  SettingsSection,
  Slider,
} from "@myoxus/ui-facade";
import {
  ConnectorMode,
  DefaultTheme,
  FontFamily,
  FontStyle,
  FontWeight,
  HIGHLIGHTER_LINE_WIDTHS,
  LineWidth,
  PointStyle,
  resolveColor,
  ShapeStyle,
  StrokeStyle,
  TextAlign,
} from "@virgultum/editor/model";
import { useMemo, useState } from "react";

import { EdgelessStylePreview } from "../general-setting/editor/edgeless/preview";
import {
  buildPaletteEntries,
  SchemaSettingsSection,
  type SettingFieldDescriptor,
  type SettingOption,
  type SettingSectionSpec,
  translatePaletteLabel,
  useResolvedColorScheme,
} from "./schema-renderer";

type EdgelessDefaultTheme = EditorSettingSchema["edgelessDefaultTheme"];

const FONT_WEIGHT_OPTIONS: readonly SettingOption[] = [
  { value: FontWeight.Light, label: "Light" },
  { value: FontWeight.Regular, label: "Regular" },
  { value: FontWeight.SemiBold, label: "SemiBold" },
];

const FONT_STYLE_OPTIONS: readonly SettingOption[] = [
  { value: FontStyle.Normal, label: "Normal" },
  { value: FontStyle.Italic, label: "Italic" },
];

const TEXT_ALIGN_OPTIONS: readonly SettingOption[] = [
  { value: TextAlign.Left, label: "Left" },
  { value: TextAlign.Center, label: "Center" },
  { value: TextAlign.Right, label: "Right" },
];

const FONT_FAMILY_OPTIONS: readonly SettingOption[] = [
  { value: FontFamily.Inter, label: "Sans" },
  { value: FontFamily.Kalam, label: "Handwritten" },
  { value: FontFamily.Montserrat, label: "Modern" },
  { value: FontFamily.Poppins, label: "Geometric" },
  { value: FontFamily.Lora, label: "Serif" },
  { value: FontFamily.BebasNeue, label: "Display" },
  { value: FontFamily.OrelegaOne, label: "Editorial" },
];

const STROKE_STYLE_OPTIONS: readonly SettingOption[] = [
  { value: StrokeStyle.Solid, label: "Solid" },
  { value: StrokeStyle.Dash, label: "Dashed" },
  { value: StrokeStyle.None, label: "None" },
];

const LINE_WIDTH_OPTIONS: readonly SettingOption[] = [
  LineWidth.Two,
  LineWidth.Four,
  LineWidth.Six,
  LineWidth.Eight,
  LineWidth.Ten,
  LineWidth.Twelve,
].map((w) => ({ value: String(w), label: `${w}px` }));

const HIGHLIGHTER_WIDTH_OPTIONS: readonly SettingOption[] =
  HIGHLIGHTER_LINE_WIDTHS.map((w) => ({ value: String(w), label: `${w}px` }));

const ENDPOINT_OPTIONS: readonly SettingOption[] = [
  { value: PointStyle.None, label: "None" },
  { value: PointStyle.Arrow, label: "Arrow" },
  { value: PointStyle.Triangle, label: "Triangle" },
  { value: PointStyle.Circle, label: "Circle" },
  { value: PointStyle.Diamond, label: "Diamond" },
];

const CONNECTOR_MODE_OPTIONS: readonly SettingOption[] = [
  { value: String(ConnectorMode.Straight), label: "Straight" },
  { value: String(ConnectorMode.Orthogonal), label: "Elbow" },
  { value: String(ConnectorMode.Curve), label: "Curve" },
];

const SHAPE_STYLE_OPTIONS: readonly SettingOption[] = [
  { value: ShapeStyle.General, label: "General" },
  { value: ShapeStyle.Scribbled, label: "Scribbled" },
];

const TEXT_SIZE_OPTIONS: readonly SettingOption[] = edgelessTextSizeOptions.map(
  (size) => ({
    value: String(size),
    label: formatEdgelessTextSizeLabel(size),
  }),
);

const MINDMAP_LAYOUT_OPTIONS: readonly SettingOption[] = [
  { value: "0", label: "Right" },
  { value: "1", label: "Left" },
  { value: "2", label: "Balanced" },
];

const MINDMAP_STYLE_OPTIONS: readonly SettingOption[] = [1, 2, 3, 4].map(
  (s) => ({ value: String(s), label: `Style ${s}` }),
);

function paletteDisplay(
  t: ReturnType<typeof useI18n>,
  palette: ReturnType<typeof buildPaletteEntries>,
  color: Parameters<typeof resolveColor>[0],
  scheme: ReturnType<typeof useResolvedColorScheme>,
) {
  const css = resolveColor(color, scheme);
  const hit = palette.find((entry) => entry.cssValue === css);
  return {
    label: hit ? translatePaletteLabel(t, hit.key) : css,
    css,
  };
}

/**
 * Declarative cleanroom Editor Settings page driven by `EditorSettingSchema`,
 * `SchemaSettingsSection`, and lightweight AGPL `EdgelessStylePreview`.
 */
export const EditorSettings = () => {
  const t = useI18n();
  const editorSetting = useService(EditorSettingService).editorSetting;
  const featureFlag = useService(FeatureFlagService);
  const settings = useLiveData(editorSetting.settings$);
  const aiEnabled = useLiveData(featureFlag.flags.enable_ai.$);
  const scheme = useResolvedColorScheme();

  const [pendingAiToggle, setPendingAiToggle] = useState<boolean | null>(null);

  const patch = <K extends keyof EditorSettingSchema>(
    key: K,
    value: Parameters<typeof editorSetting.set<K>>[1],
  ) => editorSetting.set(key, value);

  const palettes = useMemo(
    () => ({
      base: buildPaletteEntries(DefaultTheme.Palettes, scheme),
      note: buildPaletteEntries(
        DefaultTheme.NoteBackgroundColorPalettes,
        scheme,
      ),
      fill: buildPaletteEntries(DefaultTheme.FillColorShortPalettes, scheme),
      stroke: buildPaletteEntries(
        DefaultTheme.StrokeColorShortPalettes,
        scheme,
      ),
      text: buildPaletteEntries(
        DefaultTheme.ShapeTextColorShortPalettes,
        scheme,
      ),
      frame: buildPaletteEntries(DefaultTheme.FillColorShortPalettes, scheme),
      highlighter: buildPaletteEntries(DefaultTheme.Palettes, scheme),
    }),
    [scheme],
  );

  if (!settings) return null;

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
            <Group gap="sm" align="center" wrap="nowrap">
              <Slider
                value={settings.fontSize ?? 16}
                min={12}
                max={24}
                step={1}
                onChange={(val) => patch("fontSize", val)}
              />
              <MyoxusText typographySlot="body-small" tone="secondary">
                {settings.fontSize ? `${settings.fontSize}px` : "Theme"}
              </MyoxusText>
              {settings.fontSize !== null ? (
                <Button size="compact" onClick={() => patch("fontSize", null)}>
                  Reset
                </Button>
              ) : null}
            </Group>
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
          { value: "page", label: t["Page"]() },
          { value: "edgeless", label: t["Edgeless"]() },
          {
            value: "ask",
            label: t["com.myoxus.settings.editorSettings.ask-me-every-time"](),
          },
        ],
        onChange: (val) =>
          patch(
            "newDocDefaultMode",
            val as EditorSettingSchema["newDocDefaultMode"],
          ),
      },
      {
        kind: "switch",
        id: "enable-ai",
        label: t["com.myoxus.settings.editorSettings.general.ai.title"](),
        description:
          t["com.myoxus.settings.editorSettings.general.ai.description"](),
        checked: Boolean(aiEnabled),
        onChange: (checked) => setPendingAiToggle(checked),
      },
      ...(BUILD_CONFIG.isElectron && environment.isLinux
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
        label: "Scroll to zoom",
        checked: settings.edgelessScrollZoom,
        onChange: (checked) => patch("edgelessScrollZoom", checked),
      },
      {
        kind: "select",
        id: "edgeless-default-theme",
        label: "Canvas theme",
        value: settings.edgelessDefaultTheme,
        options: [
          { value: "specified", label: "Follow workspace" },
          { value: "auto", label: "System" },
          { value: "light", label: "Light" },
          { value: "dark", label: "Dark" },
        ],
        onChange: (val) =>
          patch("edgelessDefaultTheme", val as EdgelessDefaultTheme),
      },
    ],
  };

  const note = settings["myoxus:note"];
  const text = settings.text;
  const shape = settings["shape:rect"];
  const frame = settings["myoxus:frame"];
  const connector = settings.connector;
  const brush = settings.brush;
  const highlighter = settings.highlighter;
  const mindmap = settings.mindmap;

  const noteColor = paletteDisplay(t, palettes.note, note.background, scheme);
  const textColor = paletteDisplay(t, palettes.text, text.color, scheme);
  const shapeFill = paletteDisplay(t, palettes.fill, shape.fillColor, scheme);
  const shapeStroke = paletteDisplay(
    t,
    palettes.stroke,
    shape.strokeColor,
    scheme,
  );
  const frameColor = paletteDisplay(
    t,
    palettes.frame,
    frame.background,
    scheme,
  );
  const connColor = paletteDisplay(
    t,
    palettes.stroke,
    connector.stroke,
    scheme,
  );
  const brushColor = paletteDisplay(t, palettes.base, brush.color, scheme);
  const hiColor = paletteDisplay(
    t,
    palettes.highlighter,
    highlighter.color,
    scheme,
  );

  const edgelessToolSections: readonly SettingSectionSpec[] = [
    {
      id: "edgeless-note",
      testId: "editor-settings-section-edgeless-note",
      title: t["com.myoxus.settings.editorSettings.edgeless.note"](),
      preview: (
        <EdgelessStylePreview
          sampleTitle={t["com.myoxus.settings.editorSettings.edgeless.note"]()}
          items={[
            {
              label: "Background",
              value: noteColor.label,
              color: noteColor.css,
            },
            { label: "Border", value: note.edgeless.style.borderStyle },
            { label: "Radius", value: `${note.edgeless.style.borderRadius}px` },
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
          palette: palettes.note,
          onChange: (color) => patch("myoxus:note", { background: color }),
        },
        {
          kind: "segmented",
          id: "note-border-style",
          label: t["com.myoxus.settings.editorSettings.edgeless.note.border"](),
          value: note.edgeless.style.borderStyle,
          options: STROKE_STYLE_OPTIONS,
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
          value: String(note.edgeless.style.borderSize),
          options: LINE_WIDTH_OPTIONS,
          onChange: (val) =>
            patch("myoxus:note", {
              edgeless: { style: { borderSize: Number(val) as LineWidth } },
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
          sampleTitle={t["com.myoxus.settings.editorSettings.edgeless.text"]()}
          items={[
            { label: "Color", value: textColor.label, color: textColor.css },
            {
              label: "Size",
              value: formatEdgelessTextSizeLabel(text.fontSize),
            },
            { label: "Align", value: text.textAlign },
          ]}
        />
      ),
      fields: [
        {
          kind: "color-swatch",
          id: "text-color",
          label: "Color",
          current: text.color,
          palette: palettes.text,
          onChange: (color) => patch("text", { color }),
        },
        {
          kind: "select",
          id: "text-font",
          label: "Font",
          value: text.fontFamily,
          options: FONT_FAMILY_OPTIONS,
          onChange: (val) => patch("text", { fontFamily: val as FontFamily }),
        },
        {
          kind: "select",
          id: "text-size",
          label: "Font size",
          value: String(text.fontSize),
          options: TEXT_SIZE_OPTIONS,
          onChange: (val) => patch("text", { fontSize: Number(val) }),
        },
        {
          kind: "segmented",
          id: "text-weight",
          label: "Weight",
          value: text.fontWeight,
          options: FONT_WEIGHT_OPTIONS,
          onChange: (val) => patch("text", { fontWeight: val as FontWeight }),
        },
        {
          kind: "segmented",
          id: "text-style",
          label: "Style",
          value: text.fontStyle,
          options: FONT_STYLE_OPTIONS,
          onChange: (val) => patch("text", { fontStyle: val as FontStyle }),
        },
        {
          kind: "segmented",
          id: "text-align",
          label: "Alignment",
          value: text.textAlign,
          options: TEXT_ALIGN_OPTIONS,
          onChange: (val) => patch("text", { textAlign: val as TextAlign }),
        },
      ],
    },
    {
      id: "edgeless-shape",
      testId: "editor-settings-section-edgeless-shape",
      title: t["com.myoxus.settings.editorSettings.edgeless.shape"](),
      preview: (
        <EdgelessStylePreview
          sampleTitle={t["com.myoxus.settings.editorSettings.edgeless.shape"]()}
          items={[
            { label: "Fill", value: shapeFill.label, color: shapeFill.css },
            {
              label: "Stroke",
              value: shapeStroke.label,
              color: shapeStroke.css,
            },
            { label: "Style", value: shape.shapeStyle },
          ]}
        />
      ),
      fields: [
        {
          kind: "segmented",
          id: "shape-style",
          label: "Shape style",
          value: shape.shapeStyle,
          options: SHAPE_STYLE_OPTIONS,
          onChange: (val) =>
            patch("shape:rect", { shapeStyle: val as ShapeStyle }),
        },
        {
          kind: "color-swatch",
          id: "shape-fill",
          label: "Fill color",
          current: shape.fillColor,
          palette: palettes.fill,
          onChange: (fillColor) => patch("shape:rect", { fillColor }),
        },
        {
          kind: "color-swatch",
          id: "shape-stroke",
          label: "Stroke color",
          current: shape.strokeColor,
          palette: palettes.stroke,
          onChange: (strokeColor) => patch("shape:rect", { strokeColor }),
        },
        {
          kind: "segmented",
          id: "shape-stroke-style",
          label: "Border style",
          value: shape.strokeStyle,
          options: STROKE_STYLE_OPTIONS,
          onChange: (val) =>
            patch("shape:rect", { strokeStyle: val as StrokeStyle }),
        },
        {
          kind: "select",
          id: "shape-stroke-width",
          label: "Border width",
          value: String(shape.strokeWidth),
          options: LINE_WIDTH_OPTIONS,
          onChange: (val) => patch("shape:rect", { strokeWidth: Number(val) }),
        },
      ],
    },
    {
      id: "edgeless-frame",
      testId: "editor-settings-section-edgeless-frame",
      title: t["com.myoxus.settings.editorSettings.edgeless.frame"](),
      preview: (
        <EdgelessStylePreview
          sampleTitle={t["com.myoxus.settings.editorSettings.edgeless.frame"]()}
          items={[
            {
              label: "Background",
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
          sampleTitle={t[
            "com.myoxus.settings.editorSettings.edgeless.connecter"
          ]()}
          items={[
            { label: "Stroke", value: connColor.label, color: connColor.css },
            { label: "Width", value: `${connector.strokeWidth}px` },
            {
              label: "Endpoints",
              value: `${connector.frontEndpointStyle} / ${connector.rearEndpointStyle}`,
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
          palette: palettes.stroke,
          onChange: (stroke) => patch("connector", { stroke }),
        },
        {
          kind: "segmented",
          id: "conn-mode",
          label:
            t[
              "com.myoxus.settings.editorSettings.edgeless.connecter.connector-shape"
            ](),
          value: String(connector.mode),
          options: CONNECTOR_MODE_OPTIONS,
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
          value: connector.strokeStyle,
          options: STROKE_STYLE_OPTIONS,
          onChange: (val) =>
            patch("connector", { strokeStyle: val as StrokeStyle }),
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
          options: ENDPOINT_OPTIONS,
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
          options: ENDPOINT_OPTIONS,
          onChange: (val) =>
            patch("connector", { rearEndpointStyle: val as PointStyle }),
        },
      ],
    },
    {
      id: "edgeless-pen",
      testId: "editor-settings-section-edgeless-pen",
      title: t["com.myoxus.settings.editorSettings.edgeless.pen"](),
      preview: (
        <EdgelessStylePreview
          sampleTitle={t["com.myoxus.settings.editorSettings.edgeless.pen"]()}
          items={[
            {
              label: "Brush",
              value: `${brushColor.label} (${brush.lineWidth}px)`,
              color: brushColor.css,
            },
            {
              label: "Highlighter",
              value: `${hiColor.label} (${highlighter.lineWidth}px)`,
              color: hiColor.css,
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
          palette: palettes.base,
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
        {
          kind: "color-swatch",
          id: "hi-color",
          label: "Highlighter color",
          current: highlighter.color,
          palette: palettes.highlighter,
          onChange: (color) => patch("highlighter", { color }),
        },
        {
          kind: "select",
          id: "hi-width",
          label: "Highlighter thickness",
          value: String(highlighter.lineWidth),
          options: HIGHLIGHTER_WIDTH_OPTIONS,
          onChange: (val) => patch("highlighter", { lineWidth: Number(val) }),
        },
      ],
    },
    {
      id: "edgeless-mind-map",
      testId: "editor-settings-section-edgeless-mind-map",
      title: t["com.myoxus.settings.editorSettings.edgeless.mind-map"](),
      preview: (
        <EdgelessStylePreview
          sampleTitle={t[
            "com.myoxus.settings.editorSettings.edgeless.mind-map"
          ]()}
          items={[
            {
              label: "Layout",
              value:
                MINDMAP_LAYOUT_OPTIONS[mindmap.layoutType]?.label ?? "Right",
            },
            { label: "Style", value: `Style ${mindmap.style}` },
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
          options: MINDMAP_LAYOUT_OPTIONS,
          onChange: (val) =>
            patch("mindmap", { layoutType: Number(val) as 0 | 1 | 2 }),
        },
        {
          kind: "segmented",
          id: "mindmap-style",
          label: "Style",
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
        <SchemaSettingsSection
          section={{
            id: "page-width-fields",
            title: undefined,
            fields: [
              {
                kind: "segmented",
                id: "full-width-layout",
                label:
                  t[
                    "com.myoxus.settings.editorSettings.page.default-page-width.title"
                  ](),
                description:
                  t[
                    "com.myoxus.settings.editorSettings.page.default-page-width.description"
                  ](),
                value: settings.fullWidthLayout ? "full" : "standard",
                options: [
                  {
                    value: "standard",
                    label:
                      t[
                        "com.myoxus.settings.editorSettings.page.default-page-width.standard"
                      ](),
                  },
                  {
                    value: "full",
                    label:
                      t[
                        "com.myoxus.settings.editorSettings.page.default-page-width.full-width"
                      ](),
                  },
                ],
                onChange: (val) => patch("fullWidthLayout", val === "full"),
              },
            ],
          }}
        />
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
