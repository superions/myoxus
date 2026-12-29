// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { TextUtils } from "@virgultum/canvas-runtime/surface";
import {
  formatBlockCommand,
  formatNativeCommand,
  formatTextCommand,
  getTextAttributeState,
  isFormatSupported,
  textFormatConfigs,
} from "@virgultum/content/inlines";
import {
  textAlignConfigs,
  textConversionConfigs,
} from "@virgultum/content/rich-text";
import {
  getBlockSelectionsCommand,
  getSelectedModelsCommand,
  getTextSelectionCommand,
} from "@virgultum/core/commands";
import {
  EdgelessTextBlockModel,
  ListBlockModel,
  type ListBulletStyle,
  ParagraphBlockModel,
  TextAlign,
} from "@virgultum/core/models";
import {
  INLINE_ROOT_ATTR,
  type InlineRootElement,
} from "@virgultum/core/runtime/inline";
import {
  DocModeProvider,
  type EditorI18nMessage,
  EditorI18nProvider,
  type ToolbarActionGenerator,
  type ToolbarActionGroup,
  type ToolbarContext,
  editorBackgroundColors,
  editorMessage,
  editorTextColorLabels,
  resolveEditorMessage,
} from "@virgultum/core/services";
import { isMyoxusLabelTone } from "@virgultum/core/styles";
import type {
  HighlightType,
  MyoxusLabelTone,
  MyoxusTextAttributes,
} from "@virgultum/core/types";
import { getMostCommonValue } from "@virgultum/core/utils";
import { updateBlockAlign, updateBlockType } from "@virgultum/embeds/blocks";

const ALIGN_MESSAGE_MAP: Readonly<Record<TextAlign, EditorI18nMessage>> = {
  [TextAlign.Left]: editorMessage(
    "com.myoxus.editor.toolbar.align-left",
    "Align left",
  ),
  [TextAlign.Center]: editorMessage(
    "com.myoxus.editor.toolbar.align-center",
    "Align center",
  ),
  [TextAlign.Right]: editorMessage(
    "com.myoxus.editor.toolbar.align-right",
    "Align right",
  ),
};

const TONE_SPEC: readonly (readonly [MyoxusLabelTone, string])[] = [
  ["neutral", "Neutral"],
  ["info", "Info"],
  ["positive", "Positive"],
  ["warning", "Warning"],
  ["danger", "Danger"],
  ["accent", "Accent"],
];

const TONE_MESSAGES: Readonly<Record<MyoxusLabelTone, EditorI18nMessage>> =
  Object.fromEntries(
    TONE_SPEC.map(([tone, fallback]) => [
      tone,
      editorMessage(`com.myoxus.editor.label-tone.${tone}`, fallback),
    ]),
  ) as Record<MyoxusLabelTone, EditorI18nMessage>;

const TONE_KEYS = TONE_SPEC.map(([tone]) => tone);

const STATIC_CONVERSION_LABELS: Readonly<Record<string, EditorI18nMessage>> = {
  "myoxus:paragraph:text": editorMessage("Text", "Text"),
  "myoxus:paragraph:quote": editorMessage(
    "com.myoxus.editor.keyboard.quote",
    "Quote",
  ),
  "myoxus:list:bulleted": editorMessage(
    "com.myoxus.editor.slash.bulleted-list",
    "Bulleted List",
  ),
  "myoxus:list:numbered": editorMessage(
    "com.myoxus.editor.slash.numbered-list",
    "Numbered List",
  ),
  "myoxus:list:todo": editorMessage(
    "com.myoxus.editor.slash.todo-list",
    "To-do List",
  ),
  "myoxus:code:": editorMessage(
    "com.myoxus.editor.slash.code-block",
    "Code Block",
  ),
};

function labelForBlockConversion(
  flavour: string,
  type?: string,
): EditorI18nMessage {
  const headingMatch = type ? /^h([1-6])$/.exec(type) : null;
  if (flavour === "myoxus:paragraph" && headingMatch) {
    return editorMessage(
      "com.myoxus.editor.slash.heading-tooltip",
      "Heading #{{number}}",
      { number: headingMatch[1] },
    );
  }
  return (
    STATIC_CONVERSION_LABELS[`${flavour}:${type ?? ""}`] ??
    STATIC_CONVERSION_LABELS["myoxus:paragraph:text"]
  );
}

function supportsFormatting(ctx: ToolbarContext): boolean {
  return isFormatSupported(ctx.chain).run()[0];
}

function queryTextOrBlockModels(ctx: ToolbarContext) {
  const [matched, { selectedModels = [] }] = ctx.chain
    .tryAll((sub) => [
      sub.pipe(getTextSelectionCommand),
      sub.pipe(getBlockSelectionsCommand),
    ])
    .pipe(getSelectedModelsCommand, { types: ["text", "block"] })
    .run();
  return matched ? selectedModels : null;
}

function applyTextHighlight(ctx: ToolbarContext, styles: HighlightType): void {
  const args = { styles };
  ctx.chain
    .try((sub) => [
      sub.pipe(getTextSelectionCommand).pipe(formatTextCommand, args),
      sub.pipe(getBlockSelectionsCommand).pipe(formatBlockCommand, args),
      sub.pipe(formatNativeCommand, args),
    ])
    .run();
}

function captureNativeInlineRange(hasTextSel: boolean) {
  const domSel = document.getSelection();
  const cloned =
    !hasTextSel && domSel?.rangeCount
      ? domSel.getRangeAt(0).cloneRange()
      : undefined;
  const container = cloned?.commonAncestorContainer;
  const inlineRoot = (
    container instanceof Element ? container : container?.parentElement
  )?.closest<InlineRootElement>(`[${INLINE_ROOT_ATTR}]`);
  const editor = inlineRoot?.inlineEditor;
  const savedOffsets = cloned && editor?.toInlineRange(cloned);

  return () =>
    (savedOffsets && editor?.mounted && editor.toDomRange(savedOffsets)) ||
    cloned;
}

function queryFlatTextAndBlockModels(ctx: ToolbarContext) {
  const [matched, payload] = ctx.chain
    .pipe(getSelectedModelsCommand, { types: ["text", "block"], mode: "flat" })
    .run();
  return matched ? (payload.selectedModels ?? []) : [];
}

/** Toggles the small-heading (`eyebrow`) presentation on selected plain paragraphs. */
export const eyebrowAction = {
  id: "b.eyebrow",
  when: (ctx) => !ctx.readonly,
  generate(ctx) {
    const selectedModels = queryFlatTextAndBlockModels(ctx);
    const { store } = ctx;
    const eligible =
      selectedModels.length > 0 &&
      selectedModels.every(
        (m) => m instanceof ParagraphBlockModel && m.props.type === "text",
      );
    if (!eligible) return null;

    const ids = selectedModels.map((m) => m.id);
    const resolveTargets = () =>
      ids
        .map((id) => store.getBlock(id)?.model)
        .filter(
          (m): m is ParagraphBlockModel =>
            m instanceof ParagraphBlockModel && m.props.type === "text",
        );

    const isEyebrowSet = () => {
      const live = resolveTargets();
      return (
        live.length === ids.length &&
        live.every((p) => p.props.presentation === "eyebrow")
      );
    };

    const headingLabel = editorMessage(
      "com.myoxus.editor.paragraph.eyebrow",
      "Small heading",
    );

    return {
      label: headingLabel,
      tooltip: headingLabel,
      icon: "TextTypeIcon",
      active: isEyebrowSet,
      run() {
        const live = resolveTargets();
        if (live.length !== ids.length) return;
        const clearing = live.every((p) => p.props.presentation === "eyebrow");
        store.captureSync();
        for (const para of live) {
          if (clearing) {
            store.updateBlock(para, () => {
              Reflect.deleteProperty(para.props, "presentation");
            });
          } else {
            store.updateBlock(para, { presentation: "eyebrow" });
          }
        }
        store.captureSync();
      },
    };
  },
} as const satisfies ToolbarActionGenerator;

export function createConversionAction(): ToolbarActionGenerator {
  const menuTitle = editorMessage(
    "com.myoxus.editor.toolbar.conversions",
    "Conversions",
  );

  return {
    id: "a.conversions",
    when: supportsFormatting,
    generate(ctx) {
      const models = queryTextOrBlockModels(ctx);
      if (!models || !models.some((m) => Boolean(m.text))) return null;

      const head = models[0];
      const matchedConfig =
        textConversionConfigs.find(
          (entry) =>
            entry.flavour === head.flavour &&
            (!entry.type ||
              ("type" in head.props && head.props.type === entry.type)),
        ) ?? textConversionConfigs[0];

      const conversionEntries = textConversionConfigs
        .filter((entry) => entry.flavour !== "myoxus:divider")
        .map((entry) => ({
          id: entry.name,
          label: labelForBlockConversion(entry.flavour, entry.type),
          icon: entry.iconName,
          active: matchedConfig.name === entry.name,
          run: () => {
            ctx.chain
              .pipe(updateBlockType, {
                flavour: entry.flavour,
                ...(entry.type ? { props: { type: entry.type } } : {}),
              })
              .run();
          },
        }));

      return {
        label: menuTitle,
        icon: matchedConfig.iconName,
        control: {
          type: "menu",
          items: [...conversionEntries, eyebrowAction],
        },
      };
    },
  };
}

export function createAlignmentAction(): ToolbarActionGenerator {
  const alignTitle = editorMessage(
    "com.myoxus.editor.toolbar.alignment",
    "Alignment",
  );

  return {
    id: "b.align",
    when: supportsFormatting,
    generate(ctx) {
      const models = queryTextOrBlockModels(ctx);
      if (!models) return null;

      const dominant = getMostCommonValue(
        models.map((m) => m.props as { textAlign?: TextAlign }),
        "textAlign",
      );
      const current =
        textAlignConfigs.find((entry) => entry.textAlign === dominant) ??
        textAlignConfigs[0];

      return {
        label: alignTitle,
        icon: current.iconName,
        control: {
          type: "choice",
          presentation: "icons",
          value: current.textAlign,
          options: textAlignConfigs.map((entry) => ({
            value: entry.textAlign,
            label: ALIGN_MESSAGE_MAP[entry.textAlign],
            icon: entry.iconName,
          })),
          change: (value) => {
            ctx.chain
              .pipe(updateBlockAlign, { textAlign: value as TextAlign })
              .run();
          },
        },
      };
    },
  };
}

export function createInlineFormatGroup(): ToolbarActionGroup {
  return {
    id: "b.inline-text",
    when: supportsFormatting,
    actions: textFormatConfigs.map((entry, idx) => ({
      id: entry.id,
      icon: entry.iconName,
      score: idx,
      tooltip: entry.name,
      run: ({ host }) => entry.action(host),
      active: ({ host }) => entry.activeWhen(host),
    })),
  };
}

/** Builds foreground/background text highlight controls. */
export function createHighlightActionGroup(
  includeRegularBackgrounds = true,
): ToolbarActionGroup {
  const foregroundEntries = () =>
    Object.entries(editorTextColorLabels).map(([name, label]) => ({
      id: name,
      label,
      value: `var(--myoxus-text-highlight-foreground-${name})`,
      swatch: `var(--myoxus-text-highlight-foreground-${name})`,
    }));

  const regularBackgroundEntries = () =>
    editorBackgroundColors
      .filter((entry) => !entry.name.startsWith("neon-"))
      .map((entry) => ({
        id: entry.name,
        label: entry.label,
        value: entry.background,
        swatch: entry.background,
      }));

  const markerBackgroundEntries = () =>
    editorBackgroundColors
      .filter((entry) => entry.name.startsWith("neon-"))
      .map((entry) => ({
        id: includeRegularBackgrounds
          ? entry.name
          : entry.name.replace("neon-", ""),
        label: entry.label,
        value: entry.background,
        swatch: entry.background,
      }));

  const buildMenu = (ctx: ToolbarContext, channel: "color" | "background") => {
    const resetOption = {
      id: "default",
      icon: "ResetIcon" as const,
      label:
        channel === "color"
          ? editorMessage(
              "com.myoxus.editor.keyboard.default-color",
              "Default Color",
            )
          : editorMessage("com.myoxus.editor.table.color.default", "Default"),
      run: () => applyTextHighlight(ctx, { [channel]: null }),
    };

    if (channel === "color") {
      return {
        type: "menu" as const,
        items: [
          resetOption,
          ...foregroundEntries().map((choice) => ({
            id: choice.id,
            swatch: choice.swatch,
            label: choice.label,
            run: () => applyTextHighlight(ctx, { color: choice.value }),
          })),
        ],
      };
    }

    if (includeRegularBackgrounds) {
      return {
        type: "menu" as const,
        items: [
          resetOption,
          {
            id: "group.bg-regular",
            label: editorMessage(
              "com.myoxus.editor.toolbar.background-color",
              "Background Color",
            ),
            actions: regularBackgroundEntries().map((choice) => ({
              id: choice.id,
              swatch: choice.swatch,
              label: choice.label,
              run: () => applyTextHighlight(ctx, { background: choice.value }),
            })),
          },
          {
            id: "group.bg-marker",
            label: editorMessage(
              "com.myoxus.editor.toolbar.text-marker",
              "Text highlight",
            ),
            actions: markerBackgroundEntries().map((choice) => ({
              id: choice.id,
              swatch: choice.swatch,
              label: choice.label,
              run: () => applyTextHighlight(ctx, { background: choice.value }),
            })),
          },
        ],
      };
    }

    return {
      type: "menu" as const,
      items: [
        resetOption,
        ...markerBackgroundEntries().map((choice) => ({
          id: choice.id,
          swatch: choice.swatch,
          label: choice.label,
          run: () => applyTextHighlight(ctx, { background: choice.value }),
        })),
      ],
    };
  };

  return {
    id: "c.highlight",
    when: supportsFormatting,
    actions: [
      {
        id: "color",
        score: 0,
        icon: "TextColorIcon",
        label: editorMessage(
          "com.myoxus.editor.toolbar.text-color",
          "Text color",
        ),
        control: (ctx) => buildMenu(ctx, "color"),
      },
      {
        id: "background",
        score: 1,
        icon: "HighLightLinearIcon",
        label: editorMessage(
          "com.myoxus.editor.toolbar.background-color",
          "Background Color",
        ),
        control: (ctx) => buildMenu(ctx, "background"),
      },
    ],
  };
}

export const highlightActionGroup = createHighlightActionGroup();

export const labelToneAction: ToolbarActionGenerator = {
  id: "c.label-tone",
  when: (ctx) => !ctx.readonly && supportsFormatting(ctx),
  generate({ chain, std }) {
    const [ok, { textAttributeState }] = chain
      .pipe(getTextAttributeState, { key: "labelTone" })
      .run();
    if (!ok || !textAttributeState) return null;

    const i18n = std.getOptional(EditorI18nProvider) ?? undefined;
    const renderMsg = (msg: EditorI18nMessage) =>
      resolveEditorMessage(msg, i18n);

    const activeTone = isMyoxusLabelTone(textAttributeState.value)
      ? textAttributeState.value
      : undefined;

    const [hasTextSel, { currentTextSelection }] = chain
      .pipe(getTextSelectionCommand)
      .run();
    const resolveNativeRange = captureNativeInlineRange(hasTextSel);

    const refocusSelection = () => {
      if (hasTextSel && currentTextSelection) {
        std.range.syncTextSelectionToRange(currentTextSelection);
      } else {
        const range = resolveNativeRange();
        if (range) std.range.set(range);
      }
    };

    const writeTone = (tone: MyoxusLabelTone | null) => {
      const styles: MyoxusTextAttributes = { labelTone: tone };
      if (hasTextSel && currentTextSelection) {
        std.range.syncTextSelectionToRange(currentTextSelection);
        chain
          .pipe(formatTextCommand, {
            styles,
            textSelection: currentTextSelection,
          })
          .run();
        return;
      }
      const nativePayload: { styles: MyoxusTextAttributes; range?: Range } = {
        styles,
        range: resolveNativeRange(),
      };
      chain
        .try((sub) => [
          sub.pipe(getBlockSelectionsCommand).pipe(formatBlockCommand, {
            styles,
          }),
          sub.pipe(formatNativeCommand, nativePayload),
        ])
        .run();
    };

    const headingMsg = editorMessage(
      "com.myoxus.editor.label-tone.label",
      "Label tone",
    );
    const mixedMsg = editorMessage(
      "com.myoxus.editor.label-tone.mixed",
      "Mixed",
    );
    const clearMsg = editorMessage(
      "com.myoxus.editor.label-tone.clear",
      "Clear label tone",
    );

    const summary = textAttributeState.mixed
      ? renderMsg(mixedMsg)
      : activeTone
        ? renderMsg(TONE_MESSAGES[activeTone])
        : renderMsg(clearMsg);

    return {
      label: `${renderMsg(headingMsg)}: ${summary}`,
      icon: "TagsIcon",
      active: Boolean(activeTone) && !textAttributeState.mixed,
      control: {
        type: "menu",
        onClose: refocusSelection,
        items: [
          ...TONE_KEYS.map((tone) => ({
            id: tone,
            label: TONE_MESSAGES[tone],
            active: !textAttributeState.mixed && activeTone === tone,
            run: () => {
              writeTone(tone);
              refocusSelection();
            },
          })),
          {
            id: "clear",
            label: clearMsg,
            active: !textAttributeState.mixed && activeTone === undefined,
            run: () => {
              writeTone(null);
              refocusSelection();
            },
          },
        ],
      },
    };
  },
};

function isEdgelessMode(ctx: ToolbarContext): boolean {
  return ctx.std.getOptional(DocModeProvider)?.getEditorMode() === "edgeless";
}

function findEnclosingEdgelessText(
  ctx: ToolbarContext,
): EdgelessTextBlockModel | null {
  const models = queryTextOrBlockModels(ctx);
  if (!models?.length) return null;
  let current = ctx.store.getParent(models[0]);
  while (current) {
    if (current instanceof EdgelessTextBlockModel) return current;
    current = ctx.store.getParent(current);
  }
  return null;
}

const PRESENTATION_FONT_SIZES = [
  10, 11, 12, 14, 16, 18, 20, 24, 28, 32, 36, 44, 54, 64, 72, 96,
] as const;

/**
 * Presentation-only (Edgeless) inline Font Family dropdown exposing the entire
 * server-projected font catalog without affecting Page mode.
 */
export const edgelessFontFamilyAction: ToolbarActionGenerator = {
  id: "b.edgeless-font-family",
  when: (ctx) =>
    !ctx.readonly && supportsFormatting(ctx) && isEdgelessMode(ctx),
  generate(ctx) {
    const { chain, std } = ctx;
    const [ok, { textAttributeState }] = chain
      .pipe(getTextAttributeState, { key: "fontFamily" })
      .run();
    if (!ok || !textAttributeState) return null;

    const families = TextUtils.getFontFamilies();
    if (!families.length) return null;

    const i18n = std.getOptional(EditorI18nProvider) ?? undefined;
    const renderMsg = (msg: EditorI18nMessage) =>
      resolveEditorMessage(msg, i18n);

    const enclosing = findEnclosingEdgelessText(ctx);
    const inheritedFont = enclosing?.props.fontFamily
      ? TextUtils.getFontFamilyName(enclosing.props.fontFamily)
      : undefined;
    const rawActive =
      typeof textAttributeState.value === "string" &&
      textAttributeState.value.trim().length > 0
        ? TextUtils.getFontFamilyName(textAttributeState.value)
        : undefined;
    const displayFont = textAttributeState.mixed
      ? renderMsg(editorMessage("com.myoxus.editor.label-tone.mixed", "Mixed"))
      : (rawActive ??
        inheritedFont ??
        renderMsg(editorMessage("com.myoxus.editor.toolbar.font", "Font")));

    const [hasTextSel, { currentTextSelection }] = chain
      .pipe(getTextSelectionCommand)
      .run();
    const resolveNativeRange = captureNativeInlineRange(hasTextSel);
    const refocusSelection = () => {
      if (hasTextSel && currentTextSelection) {
        std.range.syncTextSelectionToRange(currentTextSelection);
      } else {
        const range = resolveNativeRange();
        if (range) std.range.set(range);
      }
    };

    const writeFont = (fontFamily: string | null) => {
      const styles: MyoxusTextAttributes = { fontFamily };
      if (hasTextSel && currentTextSelection) {
        std.range.syncTextSelectionToRange(currentTextSelection);
        chain
          .pipe(formatTextCommand, {
            styles,
            textSelection: currentTextSelection,
          })
          .run();
        return;
      }
      const nativePayload: { styles: MyoxusTextAttributes; range?: Range } = {
        styles,
        range: resolveNativeRange(),
      };
      chain
        .try((sub) => [
          sub.pipe(getBlockSelectionsCommand).pipe(formatBlockCommand, {
            styles,
          }),
          sub.pipe(formatNativeCommand, nativePayload),
        ])
        .run();
    };

    const allChoices =
      rawActive && !families.includes(rawActive)
        ? [rawActive, ...families]
        : families;

    const defaultMsg = editorMessage(
      "com.myoxus.editor.toolbar.font-default",
      "Default font",
    );

    return {
      label: displayFont,
      showLabel: true,
      icon: "FontIcon",
      active: Boolean(rawActive) && !textAttributeState.mixed,
      control: {
        type: "menu",
        onClose: refocusSelection,
        items: [
          {
            id: "default",
            icon: "ResetIcon" as const,
            label: defaultMsg,
            active: !textAttributeState.mixed && rawActive === undefined,
            run: () => {
              writeFont(null);
              refocusSelection();
            },
          },
          ...allChoices.map((family) => ({
            id: family,
            label: family,
            active: !textAttributeState.mixed && rawActive === family,
            run: () => {
              writeFont(family);
              refocusSelection();
            },
          })),
        ],
      },
    };
  },
};

/**
 * Presentation-only (Edgeless) inline Font Size dropdown exposing the full
 * slide typography scale (`10–96 px` plus custom imported sizes).
 */
export const edgelessFontSizeAction: ToolbarActionGenerator = {
  id: "b.edgeless-font-size",
  when: (ctx) =>
    !ctx.readonly && supportsFormatting(ctx) && isEdgelessMode(ctx),
  generate(ctx) {
    const { chain, std } = ctx;
    const [ok, { textAttributeState }] = chain
      .pipe(getTextAttributeState, { key: "fontSize" })
      .run();
    if (!ok || !textAttributeState) return null;

    const i18n = std.getOptional(EditorI18nProvider) ?? undefined;
    const renderMsg = (msg: EditorI18nMessage) =>
      resolveEditorMessage(msg, i18n);

    const activeSize =
      typeof textAttributeState.value === "number" &&
      Number.isFinite(textAttributeState.value)
        ? Math.round(textAttributeState.value)
        : undefined;
    const displaySize = textAttributeState.mixed
      ? renderMsg(editorMessage("com.myoxus.editor.label-tone.mixed", "Mixed"))
      : activeSize !== undefined
        ? `${activeSize} px`
        : renderMsg(
            editorMessage("com.myoxus.editor.toolbar.font-size", "Font size"),
          );

    const [hasTextSel, { currentTextSelection }] = chain
      .pipe(getTextSelectionCommand)
      .run();
    const resolveNativeRange = captureNativeInlineRange(hasTextSel);
    const refocusSelection = () => {
      if (hasTextSel && currentTextSelection) {
        std.range.syncTextSelectionToRange(currentTextSelection);
      } else {
        const range = resolveNativeRange();
        if (range) std.range.set(range);
      }
    };

    const writeSize = (fontSize: number | null) => {
      const styles: MyoxusTextAttributes = { fontSize };
      if (hasTextSel && currentTextSelection) {
        std.range.syncTextSelectionToRange(currentTextSelection);
        chain
          .pipe(formatTextCommand, {
            styles,
            textSelection: currentTextSelection,
          })
          .run();
        return;
      }
      const nativePayload: { styles: MyoxusTextAttributes; range?: Range } = {
        styles,
        range: resolveNativeRange(),
      };
      chain
        .try((sub) => [
          sub.pipe(getBlockSelectionsCommand).pipe(formatBlockCommand, {
            styles,
          }),
          sub.pipe(formatNativeCommand, nativePayload),
        ])
        .run();
    };

    const sizes: number[] = [...PRESENTATION_FONT_SIZES];
    if (activeSize !== undefined && !sizes.includes(activeSize)) {
      sizes.push(activeSize);
      sizes.sort((a, b) => a - b);
    }

    const defaultMsg = editorMessage(
      "com.myoxus.editor.toolbar.font-size-default",
      "Default size",
    );

    return {
      label: displaySize,
      showLabel: true,
      active: activeSize !== undefined && !textAttributeState.mixed,
      control: {
        type: "menu",
        onClose: refocusSelection,
        items: [
          {
            id: "default",
            icon: "ResetIcon" as const,
            label: defaultMsg,
            active: !textAttributeState.mixed && activeSize === undefined,
            run: () => {
              writeSize(null);
              refocusSelection();
            },
          },
          ...sizes.map((size) => ({
            id: `size-${size}`,
            label: `${size} px`,
            active: !textAttributeState.mixed && activeSize === size,
            run: () => {
              writeSize(size);
              refocusSelection();
            },
          })),
        ],
      },
    };
  },
};

type EdgelessListStylePreset = {
  id: ListBulletStyle;
  listType: "bulleted" | "numbered";
  label: EditorI18nMessage;
};

const EDGELESS_LIST_STYLE_PRESETS: readonly EdgelessListStylePreset[] = [
  {
    id: "disc",
    listType: "bulleted",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.disc",
      "• Filled round",
    ),
  },
  {
    id: "circle",
    listType: "bulleted",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.circle",
      "○ Hollow round",
    ),
  },
  {
    id: "square",
    listType: "bulleted",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.square",
      "▪ Filled square",
    ),
  },
  {
    id: "hollow-square",
    listType: "bulleted",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.hollow-square",
      "▫ Hollow square",
    ),
  },
  {
    id: "diamond",
    listType: "bulleted",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.diamond",
      "❖ Diamond",
    ),
  },
  {
    id: "arrow",
    listType: "bulleted",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.arrow",
      "▸ Arrow",
    ),
  },
  {
    id: "check",
    listType: "bulleted",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.check",
      "✓ Checkmark",
    ),
  },
  {
    id: "dash",
    listType: "bulleted",
    label: editorMessage("com.myoxus.editor.toolbar.list-style.dash", "– Dash"),
  },
  {
    id: "decimal",
    listType: "numbered",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.decimal",
      "1. Numbers (1. 2. 3.)",
    ),
  },
  {
    id: "decimal-paren",
    listType: "numbered",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.decimal-paren",
      "1) Numbers (1) 2) 3))",
    ),
  },
  {
    id: "upper-alpha",
    listType: "numbered",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.upper-alpha",
      "A. Uppercase letters",
    ),
  },
  {
    id: "lower-alpha",
    listType: "numbered",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.lower-alpha",
      "a. Lowercase letters",
    ),
  },
  {
    id: "upper-roman",
    listType: "numbered",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.upper-roman",
      "I. Roman numerals",
    ),
  },
  {
    id: "lower-roman",
    listType: "numbered",
    label: editorMessage(
      "com.myoxus.editor.toolbar.list-style.lower-roman",
      "i. Lowercase roman",
    ),
  },
];

/**
 * Presentation-only (Edgeless) PowerPoint-style Bullets & Numbering ("Gliederungszeichen")
 * dropdown for paragraphs and lists inside slides.
 */
export const edgelessListStyleAction: ToolbarActionGenerator = {
  id: "b.edgeless-list-style",
  when: (ctx) =>
    !ctx.readonly && supportsFormatting(ctx) && isEdgelessMode(ctx),
  generate(ctx) {
    const models = queryTextOrBlockModels(ctx);
    if (!models?.length) return null;
    const eligible = models.filter(
      (m): m is ParagraphBlockModel | ListBlockModel =>
        m instanceof ParagraphBlockModel || m instanceof ListBlockModel,
    );
    if (!eligible.length) return null;

    const head = eligible[0];
    const activeListType =
      head instanceof ListBlockModel ? head.props.type : undefined;
    const activeBulletStyle =
      head instanceof ListBlockModel
        ? (head.props.bulletStyle ??
          (head.props.type === "numbered"
            ? "decimal"
            : head.props.type === "bulleted"
              ? "disc"
              : undefined))
        : undefined;

    const [hasTextSel, { currentTextSelection }] = ctx.chain
      .pipe(getTextSelectionCommand)
      .run();
    const resolveNativeRange = captureNativeInlineRange(hasTextSel);
    const refocusSelection = () => {
      if (hasTextSel && currentTextSelection) {
        ctx.std.range.syncTextSelectionToRange(currentTextSelection);
      } else {
        const range = resolveNativeRange();
        if (range) ctx.std.range.set(range);
      }
    };

    const applyNone = () => {
      ctx.chain
        .pipe(updateBlockType, {
          flavour: "myoxus:paragraph",
          props: { type: "text" },
        })
        .run();
    };

    const applyPreset = (preset: EdgelessListStylePreset) => {
      const liveLists = eligible
        .map((m) => ctx.store.getBlock(m.id)?.model)
        .filter((m): m is ListBlockModel => m instanceof ListBlockModel);
      if (liveLists.length === eligible.length) {
        ctx.store.captureSync();
        for (const list of liveLists) {
          ctx.store.updateBlock(list, {
            type: preset.listType,
            bulletStyle: preset.id,
            ...(preset.listType === "numbered" ? {} : { order: null }),
          });
        }
        ctx.store.captureSync();
        return;
      }
      const [, payload] = ctx.chain
        .pipe(updateBlockType, {
          flavour: "myoxus:list",
          props: {
            type: preset.listType,
            bulletStyle: preset.id,
          },
        })
        .run();
      const updated = payload.updatedBlocks ?? [];
      if (updated.length > 0) {
        ctx.store.captureSync();
        for (const block of updated) {
          if (block instanceof ListBlockModel) {
            ctx.store.updateBlock(block, {
              type: preset.listType,
              bulletStyle: preset.id,
            });
          }
        }
        ctx.store.captureSync();
      }
    };

    return {
      label: editorMessage(
        "com.myoxus.editor.toolbar.list-style",
        "Bullets & numbering",
      ),
      icon:
        activeListType === "numbered" ? "NumberedListIcon" : "BulletedListIcon",
      active: activeListType === "bulleted" || activeListType === "numbered",
      control: {
        type: "menu",
        onClose: refocusSelection,
        items: [
          {
            id: "none",
            icon: "ResetIcon" as const,
            label: editorMessage(
              "com.myoxus.editor.toolbar.list-style.none",
              "No bullet or number",
            ),
            active: activeListType === undefined,
            run: () => {
              applyNone();
              refocusSelection();
            },
          },
          ...EDGELESS_LIST_STYLE_PRESETS.map((preset) => ({
            id: preset.id,
            label: preset.label,
            active:
              activeListType === preset.listType &&
              activeBulletStyle === preset.id,
            run: () => {
              applyPreset(preset);
              refocusSelection();
            },
          })),
        ],
      },
    };
  },
};
