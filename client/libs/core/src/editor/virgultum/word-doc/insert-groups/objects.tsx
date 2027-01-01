// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  AddTextIcon,
  ArrowShapeIcon,
  CalendarDaysIcon,
  CheckBoxCheckLinearIcon,
  ChevronDownIcon,
  CircleIcon,
  DiamondIcon,
  FileTextIcon,
  HeartPanelIcon,
  ListChecksIcon,
  RoundedRectangleIcon,
  ShapesIcon,
  SquareIcon,
  StarIcon,
  TextIcon,
  TriangleIcon,
  TypeIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Group,
  Menu,
  MenuItem,
  Stack,
  ToolbarRibbonGroup,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  applyWordColorTintShade,
  DEFAULT_WORD_THEME_COLORS,
  getWordDocObjects,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  type WordDocParaBlock,
  type WordDocTextSelection,
} from "@virgultum/content/word-doc";
import {
  checkControlRangeEditability,
  controlKindTakesTyping,
  createDefaultCheckBoxKind,
  insertContentControl,
  insertWordShape,
  isStoryInsideTextbox,
  listContentControls,
  prepareEditableControlForDirectTyping,
  type WordDocControlKind,
  type WordDocRgb,
  type WordDocShapeKind,
} from "@virgultum/content/word-doc/objects-ops";
import { type MouseEvent as ReactMouseEvent, useMemo } from "react";
import * as Y from "yjs";

import { findLiveEmbedOffset } from "../node-renderers/image-view";
import { focusWordStoryBlock } from "../node-renderers/table-view";
import {
  deleteTextSelectionInSession,
  getResolvedTypingAttrsAt,
} from "../selection-ops";
import type { WordDocInsertGroupProps } from "./index";

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function resolveInsertionRange(props: WordDocInsertGroupProps): {
  readonly storyId: string;
  readonly startBlockId: string;
  readonly startOffset: number;
  readonly endBlockId: string;
  readonly endOffset: number;
  readonly hasNonCollapsedSelection: boolean;
  readonly textSelection: WordDocTextSelection | null;
} | null {
  const { session, activeStoryId } = props;
  const sel = session.selection;
  if (sel && sel.kind === "text" && sel.storyId === activeStoryId) {
    const ordered = normalizeTextSelectionOrder(session.ydoc, sel);
    return {
      storyId: activeStoryId,
      startBlockId: ordered.start.blockId,
      startOffset: ordered.start.offset,
      endBlockId: ordered.end.blockId,
      endOffset: ordered.end.offset,
      hasNonCollapsedSelection:
        ordered.start.blockId !== ordered.end.blockId ||
        ordered.start.offset !== ordered.end.offset,
      textSelection: sel,
    };
  }
  if (sel && sel.kind === "object" && sel.storyId === activeStoryId) {
    // If the selected object is a Content Control's `controlStart` marker,
    // place new insertions after the entire control (`controlEnd + 1`) rather
    // than at `startOffset + 1` inside the control (which would be rejected on
    // non-typing controls like DropDown/CheckBox).
    const selectedControl = listContentControls(
      session.ydoc,
      activeStoryId,
    ).find((r) => r.startObjId === sel.objId || r.endObjId === sel.objId);
    if (selectedControl) {
      const endPara = listOrderedStoryBlocks(session.ydoc, activeStoryId).find(
        (b): b is WordDocParaBlock =>
          b.kind === "para" && b.blockId === selectedControl.endBlockId,
      );
      const afterEnd = Math.min(
        endPara?.text.length ?? selectedControl.endOffset + 1,
        selectedControl.endOffset + 1,
      );
      return {
        storyId: activeStoryId,
        startBlockId: selectedControl.endBlockId,
        startOffset: afterEnd,
        endBlockId: selectedControl.endBlockId,
        endOffset: afterEnd,
        hasNonCollapsedSelection: false,
        textSelection: null,
      };
    }

    const live = findLiveEmbedOffset(
      session.ydoc,
      activeStoryId,
      sel.blockId,
      sel.objId,
      sel.offset,
    );
    const afterOffset = Math.min(live.textLength, live.offset + 1);
    return {
      storyId: activeStoryId,
      startBlockId: sel.blockId,
      startOffset: afterOffset,
      endBlockId: sel.blockId,
      endOffset: afterOffset,
      hasNonCollapsedSelection: false,
      textSelection: null,
    };
  }
  const firstPara = listOrderedStoryBlocks(session.ydoc, activeStoryId).find(
    (b): b is WordDocParaBlock => b.kind === "para",
  );
  if (!firstPara) return null;
  return {
    storyId: activeStoryId,
    startBlockId: firstPara.blockId,
    startOffset: firstPara.text.length,
    endBlockId: firstPara.blockId,
    endOffset: firstPara.text.length,
    hasNonCollapsedSelection: false,
    textSelection: null,
  };
}

function getDefaultShapePalette(): {
  readonly fill: WordDocRgb;
  readonly stroke: WordDocRgb;
  readonly textBoxFill: WordDocRgb;
  readonly textBoxStroke: WordDocRgb;
} {
  const accent1: WordDocRgb =
    DEFAULT_WORD_THEME_COLORS.find((c) => c.slot === "accent1")?.rgb ??
    ([68, 114, 196] as const);
  const dk2: WordDocRgb =
    DEFAULT_WORD_THEME_COLORS.find((c) => c.slot === "dk2")?.rgb ??
    ([68, 84, 106] as const);
  return {
    fill: applyWordColorTintShade(accent1, 0.78),
    stroke: accent1,
    textBoxFill: applyWordColorTintShade(dk2, 0.92),
    textBoxStroke: applyWordColorTintShade(dk2, 0.35),
  };
}

/**
 * Insert -> Shapes & Controls ribbon group (`WD-09c`):
 * inserts Text Boxes (with live collaborative nested `stories["textbox:<id>"]`),
 * basic `ShapeKind` shapes, and interactive Content Controls.
 */
export function WordDocInsertObjectsGroup(props: WordDocInsertGroupProps) {
  const t = useI18n();
  const { session, activeStoryId, readonly, onActivateStory } = props;
  const disabled = readonly || session.readonly;

  const insideTextbox = useMemo(
    () => isStoryInsideTextbox(session.ydoc, activeStoryId),
    [activeStoryId, session.ydoc],
  );

  const palette = useMemo(() => getDefaultShapePalette(), []);

  const handleInsertTextBox = () => {
    if (disabled || insideTextbox) return;
    const range = resolveInsertionRange(props);
    if (!range) return;

    const editCheck = checkControlRangeEditability(
      session.ydoc,
      range.storyId,
      range.startBlockId,
      range.startOffset,
      range.endBlockId,
      range.endOffset,
      "insert",
    );
    if (!editCheck.allowed) return;

    let createdStoryId: string | null = null;
    let createdTextBlockId: string | null = null;

    session.transactLocal(() => {
      let point =
        range.hasNonCollapsedSelection && range.textSelection
          ? deleteTextSelectionInSession(
              session,
              range.storyId,
              range.textSelection,
            )
          : { blockId: range.startBlockId, offset: range.startOffset };
      const cleared = prepareEditableControlForDirectTyping(
        session.ydoc,
        range.storyId,
        point.blockId,
        point.offset,
        session.localOrigin,
      );
      if (cleared) {
        point = cleared;
      }
      const typingAttrs = getResolvedTypingAttrsAt(
        session,
        range.storyId,
        point.blockId,
        point.offset,
      );
      const inserted = insertWordShape(
        session.ydoc,
        range.storyId,
        point.blockId,
        point.offset,
        {
          kind: "textBox",
          widthPt: 210,
          heightPt: 88,
          fill: palette.textBoxFill,
          stroke: palette.textBoxStroke,
          strokeWidth: 0.75,
          withStory: true,
          initialText: "",
          attrs: typingAttrs,
          origin: session.localOrigin,
        },
      );
      createdStoryId = inserted.storyId;
      createdTextBlockId = inserted.textBlockId;
    });

    if (createdStoryId && createdTextBlockId) {
      const storyToActivate = createdStoryId;
      const blockToFocus = createdTextBlockId;
      onActivateStory?.(storyToActivate);
      requestAnimationFrame(() => {
        focusWordStoryBlock(session, storyToActivate, blockToFocus, 0);
      });
    }
  };

  const handleInsertShape = (kind: WordDocShapeKind) => {
    if (disabled) return;
    const range = resolveInsertionRange(props);
    if (!range) return;

    const editCheck = checkControlRangeEditability(
      session.ydoc,
      range.storyId,
      range.startBlockId,
      range.startOffset,
      range.endBlockId,
      range.endOffset,
      "insert",
    );
    if (!editCheck.allowed) return;

    const isLine = kind === "line";
    let insertedObjId: string | null = null;
    let insertedBlockId = range.startBlockId;
    let insertedOffset = range.startOffset;

    session.transactLocal(() => {
      let point =
        range.hasNonCollapsedSelection && range.textSelection
          ? deleteTextSelectionInSession(
              session,
              range.storyId,
              range.textSelection,
            )
          : { blockId: range.startBlockId, offset: range.startOffset };
      const cleared = prepareEditableControlForDirectTyping(
        session.ydoc,
        range.storyId,
        point.blockId,
        point.offset,
        session.localOrigin,
      );
      if (cleared) {
        point = cleared;
      }
      const typingAttrs = getResolvedTypingAttrsAt(
        session,
        range.storyId,
        point.blockId,
        point.offset,
      );
      const res = insertWordShape(
        session.ydoc,
        range.storyId,
        point.blockId,
        point.offset,
        {
          kind,
          widthPt: isLine ? 180 : 120,
          heightPt: isLine ? 18 : 72,
          fill: isLine ? null : palette.fill,
          stroke: palette.stroke,
          strokeWidth: isLine ? 1.5 : 1,
          withStory: false,
          attrs: typingAttrs,
          origin: session.localOrigin,
        },
      );
      insertedObjId = res.objId;
      insertedBlockId = point.blockId;
      insertedOffset = res.offset;
    });

    if (insertedObjId) {
      session.commitSelection({
        kind: "object",
        storyId: range.storyId,
        blockId: insertedBlockId,
        objId: insertedObjId,
        offset: insertedOffset,
      });
    }
  };

  const handleInsertControl = (
    controlType:
      "checkBox" | "dropDown" | "comboBox" | "date" | "text" | "richText",
  ) => {
    if (disabled) return;
    const range = resolveInsertionRange(props);
    if (!range) return;

    let kind: WordDocControlKind;
    let title: string;
    const defaultItems = [
      {
        display: t["com.myoxus.word-doc.control.default-option-1"](),
        value: "option-1",
      },
      {
        display: t["com.myoxus.word-doc.control.default-option-2"](),
        value: "option-2",
      },
      {
        display: t["com.myoxus.word-doc.control.default-option-3"](),
        value: "option-3",
      },
    ];

    switch (controlType) {
      case "checkBox":
        kind = createDefaultCheckBoxKind(false);
        title = t["com.myoxus.word-doc.control.kind.checkbox"]();
        break;
      case "dropDown":
        kind = { type: "dropDown", items: defaultItems };
        title = t["com.myoxus.word-doc.control.kind.dropdown"]();
        break;
      case "comboBox":
        kind = { type: "comboBox", items: defaultItems };
        title = t["com.myoxus.word-doc.control.kind.combobox"]();
        break;
      case "date":
        kind = { type: "date", format: "yyyy-MM-dd" };
        title = t["com.myoxus.word-doc.control.kind.date"]();
        break;
      case "text":
        kind = {
          type: "text",
          multiLine:
            range.hasNonCollapsedSelection &&
            range.startBlockId !== range.endBlockId,
        };
        title = t["com.myoxus.word-doc.control.kind.text"]();
        break;
      case "richText":
      default:
        kind = { type: "richText" };
        title = t["com.myoxus.word-doc.control.kind.richtext"]();
        break;
    }

    // Wrap selected text only for text/richText controls; structured widgets
    // (checkBox/dropDown/comboBox/date) insert cleanly at the caret end so they
    // never turn unrelated arbitrary text into a checkbox glyph or cross an
    // existing control boundary.
    const wrapSelection =
      range.hasNonCollapsedSelection &&
      (controlType === "text" || controlType === "richText");

    let startBlockId = wrapSelection ? range.startBlockId : range.endBlockId;
    let startOffset = wrapSelection ? range.startOffset : range.endOffset;
    let endBlockId = range.endBlockId;
    let endOffset = range.endOffset;

    const editCheck = checkControlRangeEditability(
      session.ydoc,
      range.storyId,
      startBlockId,
      startOffset,
      endBlockId,
      endOffset,
      "insert",
    );
    if (!editCheck.allowed) return;

    let insertedStartObjId: string | null = null;
    session.transactLocal(() => {
      if (!wrapSelection) {
        const cleared = prepareEditableControlForDirectTyping(
          session.ydoc,
          range.storyId,
          startBlockId,
          startOffset,
          session.localOrigin,
        );
        if (cleared) {
          startBlockId = cleared.blockId;
          startOffset = cleared.offset;
          endBlockId = cleared.blockId;
          endOffset = cleared.offset;
        }
      } else {
        // If wrapping selected text inside an outer `showingPlaceholder` control,
        // flip `showingPlaceholder: false` on that outer control so future typing
        // in the outer control never wipes this nested control.
        const orderedBlocks = listOrderedStoryBlocks(
          session.ydoc,
          range.storyId,
        );
        const idxById = new Map(orderedBlocks.map((b, i) => [b.blockId, i]));
        const sIdx = idxById.get(startBlockId) ?? -1;
        const eIdx = idxById.get(endBlockId) ?? -1;
        const objects = getWordDocObjects(session.ydoc);
        if (sIdx >= 0 && eIdx >= 0 && objects) {
          for (const outer of listContentControls(
            session.ydoc,
            range.storyId,
          )) {
            if (!outer.control.showingPlaceholder) continue;
            const rsIdx = idxById.get(outer.startBlockId) ?? -1;
            const reIdx = idxById.get(outer.endBlockId) ?? -1;
            const afterStart =
              sIdx > rsIdx ||
              (sIdx === rsIdx && startOffset > outer.startOffset);
            const beforeEnd =
              eIdx < reIdx || (eIdx === reIdx && endOffset <= outer.endOffset);
            if (afterStart && beforeEnd) {
              const startObj = objects.get(outer.startObjId);
              if (startObj instanceof Y.Map) {
                startObj.set("control", {
                  ...structuredClone(outer.control),
                  showingPlaceholder: false,
                });
              }
            }
          }
        }
      }
      const inserted = insertContentControl(
        session.ydoc,
        range.storyId,
        startBlockId,
        startOffset,
        endBlockId,
        endOffset,
        {
          kind,
          title,
          origin: session.localOrigin,
        },
      );
      insertedStartObjId = inserted.startObjId;
    });

    const takesTyping = controlKindTakesTyping(kind);
    requestAnimationFrame(() => {
      if (!takesTyping && insertedStartObjId) {
        const created = listContentControls(session.ydoc, range.storyId).find(
          (r) => r.startObjId === insertedStartObjId,
        );
        if (created) {
          focusWordStoryBlock(
            session,
            range.storyId,
            created.endBlockId,
            created.endOffset + 1,
          );
          return;
        }
      }
      focusWordStoryBlock(
        session,
        range.storyId,
        startBlockId,
        startOffset + 1,
      );
    });
  };

  const shapeChoices: ReadonlyArray<{
    readonly kind: WordDocShapeKind;
    readonly label: string;
    readonly icon: React.ReactNode;
  }> = [
    {
      kind: "rectangle",
      label: t["com.myoxus.word-doc.shape.kind.rectangle"](),
      icon: <SquareIcon />,
    },
    {
      kind: "roundedRectangle",
      label: t["com.myoxus.word-doc.shape.kind.rounded-rectangle"](),
      icon: <RoundedRectangleIcon />,
    },
    {
      kind: "ellipse",
      label: t["com.myoxus.word-doc.shape.kind.ellipse"](),
      icon: <CircleIcon />,
    },
    {
      kind: "triangle",
      label: t["com.myoxus.word-doc.shape.kind.triangle"](),
      icon: <TriangleIcon />,
    },
    {
      kind: "diamond",
      label: t["com.myoxus.word-doc.shape.kind.diamond"](),
      icon: <DiamondIcon />,
    },
    {
      kind: "arrow",
      label: t["com.myoxus.word-doc.shape.kind.arrow"](),
      icon: <ArrowShapeIcon />,
    },
    {
      kind: "star",
      label: t["com.myoxus.word-doc.shape.kind.star"](),
      icon: <StarIcon />,
    },
    {
      kind: "heart",
      label: t["com.myoxus.word-doc.shape.kind.heart"](),
      icon: <HeartPanelIcon />,
    },
    {
      kind: "line",
      label: t["com.myoxus.word-doc.shape.kind.line"](),
      icon: <TextIcon />,
    },
  ];

  const textBoxBtn = (
    <Button
      size="compact"
      variant="plain"
      prefix={<AddTextIcon />}
      disabled={disabled || insideTextbox}
      data-testid="word-doc-insert-textbox-btn"
      onMouseDown={keepEditorFocus}
      onClick={handleInsertTextBox}
    >
      {t["com.myoxus.word-doc.object.textbox"]()}
    </Button>
  );

  return (
    <ToolbarRibbonGroup label={t["com.myoxus.word-doc.objects.group"]()}>
      <Stack gap="2xs">
        <Group gap="2xs" wrap="nowrap">
          {insideTextbox ? (
            <Tooltip
              content={t["com.myoxus.word-doc.objects.no-nested-textbox"]()}
            >
              <span>{textBoxBtn}</span>
            </Tooltip>
          ) : (
            textBoxBtn
          )}

          <Menu
            rootOptions={{ returnFocus: false }}
            items={shapeChoices.map((choice) => (
              <MenuItem
                key={choice.kind}
                prefixIcon={choice.icon}
                disabled={disabled}
                data-testid={`word-doc-insert-shape-${choice.kind}`}
                onSelect={() => handleInsertShape(choice.kind)}
              >
                {choice.label}
              </MenuItem>
            ))}
          >
            <Button
              size="compact"
              variant="plain"
              prefix={<ShapesIcon />}
              suffix={<ChevronDownIcon />}
              disabled={disabled}
              data-testid="word-doc-insert-shape-btn"
              onMouseDown={keepEditorFocus}
            >
              {t["com.myoxus.word-doc.objects.shapes"]()}
            </Button>
          </Menu>
        </Group>

        <Group gap="2xs" wrap="nowrap">
          <Menu
            rootOptions={{ returnFocus: false }}
            items={
              <>
                <MenuItem
                  prefixIcon={<CheckBoxCheckLinearIcon />}
                  disabled={disabled}
                  data-testid="word-doc-insert-control-checkbox"
                  onSelect={() => handleInsertControl("checkBox")}
                >
                  {t["com.myoxus.word-doc.control.kind.checkbox"]()}
                </MenuItem>
                <MenuItem
                  prefixIcon={<ListChecksIcon />}
                  disabled={disabled}
                  data-testid="word-doc-insert-control-dropdown"
                  onSelect={() => handleInsertControl("dropDown")}
                >
                  {t["com.myoxus.word-doc.control.kind.dropdown"]()}
                </MenuItem>
                <MenuItem
                  prefixIcon={<ListChecksIcon />}
                  disabled={disabled}
                  data-testid="word-doc-insert-control-combobox"
                  onSelect={() => handleInsertControl("comboBox")}
                >
                  {t["com.myoxus.word-doc.control.kind.combobox"]()}
                </MenuItem>
                <MenuItem
                  prefixIcon={<CalendarDaysIcon />}
                  disabled={disabled}
                  data-testid="word-doc-insert-control-date"
                  onSelect={() => handleInsertControl("date")}
                >
                  {t["com.myoxus.word-doc.control.kind.date"]()}
                </MenuItem>
                <MenuItem
                  prefixIcon={<TypeIcon />}
                  disabled={disabled}
                  data-testid="word-doc-insert-control-text"
                  onSelect={() => handleInsertControl("text")}
                >
                  {t["com.myoxus.word-doc.control.kind.text"]()}
                </MenuItem>
                <MenuItem
                  prefixIcon={<FileTextIcon />}
                  disabled={disabled}
                  data-testid="word-doc-insert-control-richtext"
                  onSelect={() => handleInsertControl("richText")}
                >
                  {t["com.myoxus.word-doc.control.kind.richtext"]()}
                </MenuItem>
              </>
            }
          >
            <Button
              size="compact"
              variant="plain"
              prefix={<CheckBoxCheckLinearIcon />}
              suffix={<ChevronDownIcon />}
              disabled={disabled}
              data-testid="word-doc-insert-control-btn"
              onMouseDown={keepEditorFocus}
            >
              {t["com.myoxus.word-doc.objects.controls"]()}
            </Button>
          </Menu>
        </Group>
      </Stack>
    </ToolbarRibbonGroup>
  );
}
