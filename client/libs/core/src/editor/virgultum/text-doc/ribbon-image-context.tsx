// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  AlignHorizontalCenterIcon,
  AlignLeftIcon,
  AlignRightIcon,
  CaptionIcon,
  CropIcon,
  DeleteIcon,
  FlipDirectionIcon,
  InfoIcon,
  LinkIcon,
  LockIcon,
  ResetIcon,
  RotateIcon,
  UnlinkIcon,
  UnlockIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Checkbox,
  Group,
  IconButton,
  Input,
  Menu,
  MenuItem,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
  ToolbarRibbonGroup,
  ToolbarRibbonRow,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import {
  getParagraphDelta,
  getTextDocObjects,
  toPlainObject,
  type TextDocSession,
  type TextDocTextDeltaOp,
} from "@virgultum/content/text-doc";
import {
  clampDrawingDimensionPt,
  deleteWordImage,
  getWordGraphic,
  getWordImage,
  insertWordCaption,
  setWordDrawingLink,
  updateWordImage,
  TEXT_DOC_MAX_DRAWING_PT,
  TEXT_DOC_MIN_DRAWING_PT,
  type TextDocFloatAlign,
  type TextDocWrapMode,
} from "@virgultum/content/text-doc/image-ops";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { resolveGraphicKindLabel } from "./node-renderers/preserved-graphic-view";
import { focusWordStoryBlock } from "./node-renderers/table-view";

export interface TextDocImageContextRibbonProps {
  readonly session: TextDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onOpenLinkEditor?: (anchorEl: HTMLElement | null) => void;
}

const WRAP_MODES: readonly TextDocWrapMode[] = [
  "inline",
  "square",
  "tight",
  "through",
  "topAndBottom",
  "behindText",
  "inFrontOfText",
];

function wrapModeLabel(
  t: ReturnType<typeof useI18n>,
  mode: TextDocWrapMode,
): string {
  switch (mode) {
    case "inline":
      return t["com.myoxus.text-doc.image.wrap.inline"]();
    case "square":
      return t["com.myoxus.text-doc.image.wrap.square"]();
    case "tight":
      return t["com.myoxus.text-doc.image.wrap.tight"]();
    case "through":
      return t["com.myoxus.text-doc.image.wrap.through"]();
    case "topAndBottom":
      return t["com.myoxus.text-doc.image.wrap.top-bottom"]();
    case "behindText":
      return t["com.myoxus.text-doc.image.wrap.behind"]();
    case "inFrontOfText":
      return t["com.myoxus.text-doc.image.wrap.in-front"]();
  }
}

function readEmbedLinkForObject(
  session: TextDocSession,
  storyId: string,
  blockId: string,
  objId: string,
): string | null {
  const delta = getParagraphDelta(
    session.ydoc,
    storyId,
    blockId,
  ) as TextDocTextDeltaOp[];
  for (const op of delta) {
    if (
      op.insert &&
      typeof op.insert === "object" &&
      "objId" in op.insert &&
      op.insert.objId === objId
    ) {
      return typeof op.attributes?.link === "string" &&
        op.attributes.link.trim().length > 0
        ? op.attributes.link
        : null;
    }
  }
  return null;
}

function keepFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

/**
 * Contextual 2-row **Image** Ribbon tab (`WD-08b-2`), mounted automatically by
 * `TextDocRibbon` whenever an `image`, preserved `graphic`, `group`, or `shape`
 * object is selected.
 */
export function TextDocImageContextRibbon({
  session,
  readonly,
  onOpenLinkEditor,
}: TextDocImageContextRibbonProps) {
  const t = useI18n();
  const focusRafRef = useRef<number | null>(null);
  const [sessionTick, setSessionTick] = useState(0);
  const [lockAspect, setLockAspect] = useState(true);
  const [widthDraft, setWidthDraft] = useState("");
  const [heightDraft, setHeightDraft] = useState("");

  const [cropOpen, setCropOpen] = useState(false);
  const [cropTopDraft, setCropTopDraft] = useState("0");
  const [cropBottomDraft, setCropBottomDraft] = useState("0");
  const [cropLeftDraft, setCropLeftDraft] = useState("0");
  const [cropRightDraft, setCropRightDraft] = useState("0");

  const [altOpen, setAltOpen] = useState(false);
  const [altTitleDraft, setAltTitleDraft] = useState("");
  const [altDescDraft, setAltDescDraft] = useState("");
  const [altDecorativeDraft, setAltDecorativeDraft] = useState(false);

  useEffect(() => {
    return session.subscribe(() => {
      setSessionTick((v) => v + 1);
    });
  }, [session]);

  useEffect(() => {
    return () => {
      if (focusRafRef.current !== null) {
        cancelAnimationFrame(focusRafRef.current);
        focusRafRef.current = null;
      }
    };
  }, []);

  const disabled = readonly || session.readonly;
  const sel = session.selection;
  const selectedObj = sel?.kind === "object" ? sel : null;

  const objectKind = useMemo(() => {
    void sessionTick;
    if (!selectedObj) return null;
    const raw = getTextDocObjects(session.ydoc)?.get(selectedObj.objId);
    const plain = toPlainObject(raw);
    return typeof plain?.type === "string" ? plain.type : null;
  }, [selectedObj, session.ydoc, sessionTick]);

  const image = useMemo(() => {
    void sessionTick;
    return selectedObj && objectKind === "image"
      ? getWordImage(session.ydoc, selectedObj.objId)
      : null;
  }, [objectKind, selectedObj, session.ydoc, sessionTick]);

  const graphic = useMemo(() => {
    void sessionTick;
    return selectedObj && objectKind === "graphic"
      ? getWordGraphic(session.ydoc, selectedObj.objId)
      : null;
  }, [objectKind, selectedObj, session.ydoc, sessionTick]);

  const currentLink = useMemo(() => {
    void sessionTick;
    return selectedObj
      ? readEmbedLinkForObject(
          session,
          selectedObj.storyId,
          selectedObj.blockId,
          selectedObj.objId,
        )
      : null;
  }, [selectedObj, session, sessionTick]);

  const imageObjId = image?.objId;
  const imageW = image?.w;
  const imageH = image?.h;

  useEffect(() => {
    if (
      imageObjId === undefined ||
      imageW === undefined ||
      imageH === undefined
    ) {
      return;
    }
    setWidthDraft(String(Math.round(imageW)));
    setHeightDraft(String(Math.round(imageH)));
  }, [imageObjId, imageW, imageH]);

  // Close popovers whenever selection switches to a different image/object.
  useEffect(() => {
    setCropOpen(false);
    setAltOpen(false);
  }, [selectedObj?.objId]);

  const scheduleFocusStoryBlock = useCallback(
    (targetStoryId: string, targetBlockId: string, toEnd = false) => {
      if (focusRafRef.current !== null) {
        cancelAnimationFrame(focusRafRef.current);
      }
      focusRafRef.current = requestAnimationFrame(() => {
        focusRafRef.current = null;
        focusWordStoryBlock(session, targetStoryId, targetBlockId, toEnd);
      });
    },
    [session],
  );

  if (
    !selectedObj ||
    (!image && !graphic && objectKind !== "group" && objectKind !== "shape")
  ) {
    return null;
  }

  const commitWidth = () => {
    if (disabled || !image) return;
    const roundedCurrent = Math.round(image.w);
    const parsed = Number.parseFloat(widthDraft);
    if (!Number.isFinite(parsed) || parsed <= 0) {
      setWidthDraft(String(roundedCurrent));
      return;
    }
    const clamped = clampDrawingDimensionPt(parsed, image.w);
    const roundedClamped = Math.round(clamped);
    setWidthDraft(String(roundedClamped));
    if (roundedClamped === roundedCurrent) {
      return;
    }
    updateWordImage(session.ydoc, image.objId, {
      widthPt: clamped,
      lockAspectRatio: lockAspect,
      origin: session.localOrigin,
    });
  };

  const commitHeight = () => {
    if (disabled || !image) return;
    const roundedCurrent = Math.round(image.h);
    const parsed = Number.parseFloat(heightDraft);
    if (!Number.isFinite(parsed) || parsed <= 0) {
      setHeightDraft(String(roundedCurrent));
      return;
    }
    const clamped = clampDrawingDimensionPt(parsed, image.h);
    const roundedClamped = Math.round(clamped);
    setHeightDraft(String(roundedClamped));
    if (roundedClamped === roundedCurrent) {
      return;
    }
    updateWordImage(session.ydoc, image.objId, {
      heightPt: clamped,
      lockAspectRatio: lockAspect,
      origin: session.localOrigin,
    });
  };

  const openCropPopover = () => {
    if (disabled || !image) return;
    if (!cropOpen) {
      setCropLeftDraft(String(Math.round(image.crop[0] * 100)));
      setCropTopDraft(String(Math.round(image.crop[1] * 100)));
      setCropRightDraft(String(Math.round(image.crop[2] * 100)));
      setCropBottomDraft(String(Math.round(image.crop[3] * 100)));
    }
    setCropOpen((prev) => !prev);
  };

  const applyCrop = () => {
    if (disabled || !image) return;
    const toFraction = (raw: string) => {
      const pct = Number.parseFloat(raw);
      if (!Number.isFinite(pct) || pct <= 0) return 0;
      return Math.min(0.9, pct / 100);
    };
    updateWordImage(session.ydoc, image.objId, {
      crop: [
        toFraction(cropLeftDraft),
        toFraction(cropTopDraft),
        toFraction(cropRightDraft),
        toFraction(cropBottomDraft),
      ],
      origin: session.localOrigin,
    });
    setCropOpen(false);
  };

  const resetCrop = () => {
    if (disabled || !image) return;
    updateWordImage(session.ydoc, image.objId, {
      crop: null,
      origin: session.localOrigin,
    });
    setCropLeftDraft("0");
    setCropTopDraft("0");
    setCropRightDraft("0");
    setCropBottomDraft("0");
    setCropOpen(false);
  };

  const openAltPopover = () => {
    if (disabled || !image) return;
    if (!altOpen) {
      setAltTitleDraft(image.float.alt?.title ?? "");
      setAltDescDraft(image.alt || image.float.alt?.text || "");
      setAltDecorativeDraft(Boolean(image.float.alt?.decorative));
    }
    setAltOpen((prev) => !prev);
  };

  const applyAltText = () => {
    if (disabled || !image) return;
    updateWordImage(session.ydoc, image.objId, {
      alt: altDescDraft.trim(),
      title: altTitleDraft.trim(),
      decorative: altDecorativeDraft,
      origin: session.localOrigin,
    });
    setAltOpen(false);
  };

  const handleSetWrapMode = (mode: TextDocWrapMode) => {
    if (disabled || !image) return;
    updateWordImage(session.ydoc, image.objId, {
      float: {
        wrap: mode,
        ...(mode === "inline" ? { hAlign: undefined } : {}),
      },
      origin: session.localOrigin,
    });
  };

  const handleSetHorizontalAlign = (align: TextDocFloatAlign) => {
    if (disabled || !image) return;
    const nextWrap =
      image.float.wrap === "inline" ? "topAndBottom" : image.float.wrap;
    updateWordImage(session.ydoc, image.objId, {
      float: { wrap: nextWrap, hAlign: align },
      origin: session.localOrigin,
    });
  };

  const handleRotate90 = () => {
    if (disabled || !image) return;
    const nextRot = ((image.float.rot ?? 0) + 90) % 360;
    updateWordImage(session.ydoc, image.objId, {
      float: { rot: nextRot },
      origin: session.localOrigin,
    });
  };

  const handleFlipHorizontal = () => {
    if (disabled || !image) return;
    updateWordImage(session.ydoc, image.objId, {
      float: { flipH: !image.float.flipH },
      origin: session.localOrigin,
    });
  };

  const handleRemoveLink = () => {
    if (disabled) return;
    setWordDrawingLink(
      session.ydoc,
      selectedObj.storyId,
      selectedObj.blockId,
      selectedObj.objId,
      null,
      undefined,
      session.localOrigin,
    );
  };

  const handleInsertCaption = () => {
    if (disabled) return;
    const res = insertWordCaption(
      session.ydoc,
      selectedObj.storyId,
      selectedObj.blockId,
      {
        sequenceName: "Figure",
        label: t["com.myoxus.text-doc.image.figure-label"](),
        separator: ": ",
        captionText: "",
        origin: session.localOrigin,
      },
    );
    scheduleFocusStoryBlock(selectedObj.storyId, res.blockId, true);
  };

  const handleResetPicture = () => {
    if (disabled || !image) return;
    updateWordImage(session.ydoc, image.objId, {
      crop: null,
      float: {
        wrap: "inline",
        rot: 0,
        flipH: false,
        flipV: false,
        hAlign: undefined,
      },
      origin: session.localOrigin,
    });
  };

  const handleDeleteImage = () => {
    if (disabled || !image) return;
    const removed = deleteWordImage(
      session.ydoc,
      selectedObj.storyId,
      selectedObj.blockId,
      image.objId,
      session.localOrigin,
    );
    if (removed) {
      focusWordStoryBlock(
        session,
        selectedObj.storyId,
        selectedObj.blockId,
        false,
      );
    }
  };

  // Preserved non-image graphics (`graphic`, `group`, non-textbox `shape`) stay
  // non-destructive: expose localized preserved badge + safe caption & link actions.
  if (!image) {
    const preservedKindLabel = resolveGraphicKindLabel(
      t,
      objectKind,
      graphic?.graphicKind,
    );
    return (
      <ToolbarRibbonRow band="primary" data-testid="text-doc-ribbon-image">
        <ToolbarScrollGroup>
          <ToolbarRibbonGroup label={preservedKindLabel}>
            <Stack gap="2xs">
              <Group gap="xs" wrap="nowrap">
                <Badge tone="neutral">
                  {t["com.myoxus.text-doc.image.preserved-badge"]({
                    kind: preservedKindLabel,
                  })}
                </Badge>
              </Group>
              <MyoxusText typographySlot="caption" tone="secondary">
                {t["com.myoxus.text-doc.image.preserved-hint"]()}
              </MyoxusText>
            </Stack>
          </ToolbarRibbonGroup>

          <ToolbarRibbonGroup label={t["com.myoxus.actions"]()}>
            <Stack gap="2xs">
              <Group gap="2xs" wrap="nowrap">
                <Button
                  size="compact"
                  variant="plain"
                  prefix={<CaptionIcon />}
                  disabled={disabled}
                  data-testid="text-doc-image-insert-caption"
                  onMouseDown={keepFocus}
                  onClick={handleInsertCaption}
                >
                  {t["com.myoxus.text-doc.table.caption-insert"]()}
                </Button>
                {onOpenLinkEditor ? (
                  <Button
                    size="compact"
                    variant={currentLink ? "secondary" : "plain"}
                    prefix={<LinkIcon />}
                    disabled={disabled}
                    data-testid="text-doc-image-link-btn"
                    onMouseDown={keepFocus}
                    onClick={(event) => onOpenLinkEditor(event.currentTarget)}
                  >
                    {t["com.myoxus.editor.keyboard.link"]()}
                  </Button>
                ) : null}
                {currentLink ? (
                  <IconButton
                    size="small"
                    variant="plain"
                    disabled={disabled}
                    aria-label={t["com.myoxus.text-doc.image.remove-link"]()}
                    tooltip={t["com.myoxus.text-doc.image.remove-link"]()}
                    data-testid="text-doc-image-unlink-btn"
                    onMouseDown={keepFocus}
                    onClick={handleRemoveLink}
                  >
                    <UnlinkIcon />
                  </IconButton>
                ) : null}
              </Group>
            </Stack>
          </ToolbarRibbonGroup>
        </ToolbarScrollGroup>
      </ToolbarRibbonRow>
    );
  }

  const hasCrop = image.crop.some((v) => v > 0);
  const currentWrap = image.float.wrap;
  const currentHAlign = image.float.hAlign;

  return (
    <ToolbarRibbonRow band="primary" data-testid="text-doc-ribbon-image">
      <ToolbarScrollGroup>
        <ToolbarRibbonGroup label={t["com.myoxus.text-doc.image.group.size"]()}>
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap" align="center">
              <div className="text-doc-image-dim-field">
                <Input
                  size="default"
                  type="number"
                  min={TEXT_DOC_MIN_DRAWING_PT}
                  max={TEXT_DOC_MAX_DRAWING_PT}
                  disabled={disabled}
                  value={widthDraft}
                  aria-label={`${t["com.myoxus.editor.width"]()} (pt)`}
                  data-testid="text-doc-image-width-input"
                  onChange={setWidthDraft}
                  onBlur={commitWidth}
                  onEnter={commitWidth}
                />
              </div>
              <MyoxusText typographySlot="caption" tone="secondary">
                ×
              </MyoxusText>
              <div className="text-doc-image-dim-field">
                <Input
                  size="default"
                  type="number"
                  min={TEXT_DOC_MIN_DRAWING_PT}
                  max={TEXT_DOC_MAX_DRAWING_PT}
                  disabled={disabled}
                  value={heightDraft}
                  aria-label={`${t["com.myoxus.editor.height"]()} (pt)`}
                  data-testid="text-doc-image-height-input"
                  onChange={setHeightDraft}
                  onBlur={commitHeight}
                  onEnter={commitHeight}
                />
              </div>
              <IconButton
                size="small"
                variant={lockAspect ? "secondary" : "plain"}
                disabled={disabled}
                aria-pressed={lockAspect}
                aria-label={t["com.myoxus.text-doc.image.lock-aspect"]()}
                tooltip={t["com.myoxus.text-doc.image.lock-aspect"]()}
                data-testid="text-doc-image-lock-aspect"
                onMouseDown={keepFocus}
                onClick={() => setLockAspect((prev) => !prev)}
              >
                {lockAspect ? <LockIcon /> : <UnlockIcon />}
              </IconButton>
            </Group>

            <Group gap="2xs" wrap="nowrap">
              <Popover
                open={cropOpen && !disabled}
                onOpenChange={(next) => {
                  if (!disabled) setCropOpen(next);
                }}
                trapFocus={false}
                returnFocus={false}
                clickOutsideCapture
              >
                <PopoverTarget>
                  <Button
                    size="compact"
                    variant={hasCrop ? "secondary" : "plain"}
                    prefix={<CropIcon />}
                    disabled={disabled}
                    data-testid="text-doc-image-crop-btn"
                    onMouseDown={keepFocus}
                    onClick={openCropPopover}
                  >
                    {t["com.myoxus.text-doc.image.crop"]()}
                  </Button>
                </PopoverTarget>
                <PopoverContent data-testid="text-doc-image-crop-popover">
                  <Stack gap="xs" p="xs">
                    <MyoxusText typographySlot="label-compact">
                      {t["com.myoxus.text-doc.image.crop"]()}
                    </MyoxusText>
                    <Group gap="xs" wrap="nowrap">
                      <Input
                        size="default"
                        type="number"
                        min={0}
                        max={90}
                        label={t["com.myoxus.text-doc.image.crop-top"]()}
                        value={cropTopDraft}
                        data-testid="text-doc-image-crop-top"
                        onChange={setCropTopDraft}
                      />
                      <Input
                        size="default"
                        type="number"
                        min={0}
                        max={90}
                        label={t["com.myoxus.text-doc.image.crop-bottom"]()}
                        value={cropBottomDraft}
                        data-testid="text-doc-image-crop-bottom"
                        onChange={setCropBottomDraft}
                      />
                    </Group>
                    <Group gap="xs" wrap="nowrap">
                      <Input
                        size="default"
                        type="number"
                        min={0}
                        max={90}
                        label={t["com.myoxus.text-doc.image.crop-left"]()}
                        value={cropLeftDraft}
                        data-testid="text-doc-image-crop-left"
                        onChange={setCropLeftDraft}
                      />
                      <Input
                        size="default"
                        type="number"
                        min={0}
                        max={90}
                        label={t["com.myoxus.text-doc.image.crop-right"]()}
                        value={cropRightDraft}
                        data-testid="text-doc-image-crop-right"
                        onChange={setCropRightDraft}
                      />
                    </Group>
                    <Group justify="space-between" gap="xs">
                      <Button
                        size="compact"
                        variant="plain"
                        data-testid="text-doc-image-crop-reset"
                        onClick={resetCrop}
                      >
                        {t["com.myoxus.text-doc.image.crop-reset"]()}
                      </Button>
                      <Button
                        size="compact"
                        variant="primary"
                        data-testid="text-doc-image-crop-apply"
                        onClick={applyCrop}
                      >
                        {t["Apply"]()}
                      </Button>
                    </Group>
                  </Stack>
                </PopoverContent>
              </Popover>

              <IconButton
                size="small"
                variant={image.float.rot ? "secondary" : "plain"}
                disabled={disabled}
                aria-label={t["com.myoxus.text-doc.image.rotate-90"]()}
                tooltip={t["com.myoxus.text-doc.image.rotate-90"]()}
                data-testid="text-doc-image-rotate"
                onMouseDown={keepFocus}
                onClick={handleRotate90}
              >
                <RotateIcon />
              </IconButton>

              <IconButton
                size="small"
                variant={image.float.flipH ? "secondary" : "plain"}
                disabled={disabled}
                aria-pressed={Boolean(image.float.flipH)}
                aria-label={t["com.myoxus.text-doc.image.flip-h"]()}
                tooltip={t["com.myoxus.text-doc.image.flip-h"]()}
                data-testid="text-doc-image-flip-h"
                onMouseDown={keepFocus}
                onClick={handleFlipHorizontal}
              >
                <FlipDirectionIcon />
              </IconButton>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup
          label={t["com.myoxus.text-doc.image.group.arrange"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <Menu
                rootOptions={{ returnFocus: false, clickOutsideCapture: true }}
                items={
                  <>
                    {WRAP_MODES.map((mode) => (
                      <MenuItem
                        key={mode}
                        selected={currentWrap === mode}
                        data-testid={`text-doc-image-wrap-${mode}`}
                        onSelect={() => handleSetWrapMode(mode)}
                      >
                        {wrapModeLabel(t, mode)}
                      </MenuItem>
                    ))}
                  </>
                }
              >
                <Button
                  size="compact"
                  variant={currentWrap !== "inline" ? "secondary" : "plain"}
                  disabled={disabled}
                  aria-label={`${t["com.myoxus.text-doc.image.wrap"]()}: ${wrapModeLabel(t, currentWrap)}`}
                  data-testid="text-doc-image-wrap-menu"
                  onMouseDown={keepFocus}
                >
                  {wrapModeLabel(t, currentWrap)}
                </Button>
              </Menu>
            </Group>

            <Group
              gap="2xs"
              wrap="nowrap"
              role="group"
              aria-label={t["com.myoxus.text-doc.image.align"]()}
            >
              <IconButton
                size="small"
                variant={currentHAlign === "start" ? "secondary" : "plain"}
                disabled={disabled}
                aria-pressed={currentHAlign === "start"}
                aria-label={t["com.myoxus.editor.menu.left"]()}
                tooltip={t["com.myoxus.editor.menu.left"]()}
                data-testid="text-doc-image-align-start"
                onMouseDown={keepFocus}
                onClick={() => handleSetHorizontalAlign("start")}
              >
                <AlignLeftIcon />
              </IconButton>
              <IconButton
                size="small"
                variant={currentHAlign === "center" ? "secondary" : "plain"}
                disabled={disabled}
                aria-pressed={currentHAlign === "center"}
                aria-label={t["com.myoxus.editor.menu.center"]()}
                tooltip={t["com.myoxus.editor.menu.center"]()}
                data-testid="text-doc-image-align-center"
                onMouseDown={keepFocus}
                onClick={() => handleSetHorizontalAlign("center")}
              >
                <AlignHorizontalCenterIcon />
              </IconButton>
              <IconButton
                size="small"
                variant={currentHAlign === "end" ? "secondary" : "plain"}
                disabled={disabled}
                aria-pressed={currentHAlign === "end"}
                aria-label={t["com.myoxus.editor.menu.right"]()}
                tooltip={t["com.myoxus.editor.menu.right"]()}
                data-testid="text-doc-image-align-end"
                onMouseDown={keepFocus}
                onClick={() => handleSetHorizontalAlign("end")}
              >
                <AlignRightIcon />
              </IconButton>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup
          label={t["com.myoxus.text-doc.image.group.accessibility"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <Popover
                open={altOpen && !disabled}
                onOpenChange={(next) => {
                  if (!disabled) setAltOpen(next);
                }}
                trapFocus={false}
                returnFocus={false}
                clickOutsideCapture
              >
                <PopoverTarget>
                  <Button
                    size="compact"
                    variant={
                      image.alt ||
                      image.float.alt?.text ||
                      image.float.alt?.title ||
                      image.float.alt?.decorative
                        ? "secondary"
                        : "plain"
                    }
                    prefix={<InfoIcon />}
                    disabled={disabled}
                    data-testid="text-doc-image-alt-btn"
                    onMouseDown={keepFocus}
                    onClick={openAltPopover}
                  >
                    {t["com.myoxus.text-doc.image.alt-text"]()}
                  </Button>
                </PopoverTarget>
                <PopoverContent data-testid="text-doc-image-alt-popover">
                  <Stack gap="xs" p="xs" className="text-doc-image-alt-form">
                    <MyoxusText typographySlot="label-compact">
                      {t["com.myoxus.text-doc.image.alt-text"]()}
                    </MyoxusText>
                    <Input
                      size="default"
                      block
                      label={t["Title"]()}
                      value={altTitleDraft}
                      data-testid="text-doc-image-alt-title"
                      onChange={setAltTitleDraft}
                    />
                    <Input
                      size="default"
                      block
                      label={t["com.myoxus.common.description"]()}
                      value={altDescDraft}
                      disabled={altDecorativeDraft}
                      data-testid="text-doc-image-alt-description"
                      onChange={setAltDescDraft}
                    />
                    <Checkbox
                      checked={altDecorativeDraft}
                      label={t["com.myoxus.text-doc.image.alt-decorative"]()}
                      data-testid="text-doc-image-alt-decorative"
                      onChange={(_ev, checked) =>
                        setAltDecorativeDraft(checked)
                      }
                    />
                    <Group justify="flex-end" gap="xs">
                      <Button
                        size="compact"
                        variant="plain"
                        onClick={() => setAltOpen(false)}
                      >
                        {t["Cancel"]()}
                      </Button>
                      <Button
                        size="compact"
                        variant="primary"
                        data-testid="text-doc-image-alt-apply"
                        onClick={applyAltText}
                      >
                        {t["Apply"]()}
                      </Button>
                    </Group>
                  </Stack>
                </PopoverContent>
              </Popover>
            </Group>

            <Group gap="2xs" wrap="nowrap">
              {onOpenLinkEditor ? (
                <Button
                  size="compact"
                  variant={currentLink ? "secondary" : "plain"}
                  prefix={<LinkIcon />}
                  disabled={disabled}
                  data-testid="text-doc-image-link-btn"
                  onMouseDown={keepFocus}
                  onClick={(event) => onOpenLinkEditor(event.currentTarget)}
                >
                  {t["com.myoxus.editor.keyboard.link"]()}
                </Button>
              ) : null}
              {currentLink ? (
                <IconButton
                  size="small"
                  variant="plain"
                  disabled={disabled}
                  aria-label={t["com.myoxus.text-doc.image.remove-link"]()}
                  tooltip={t["com.myoxus.text-doc.image.remove-link"]()}
                  data-testid="text-doc-image-unlink-btn"
                  onMouseDown={keepFocus}
                  onClick={handleRemoveLink}
                >
                  <UnlinkIcon />
                </IconButton>
              ) : null}
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup label={t["com.myoxus.actions"]()}>
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <Button
                size="compact"
                variant="plain"
                prefix={<CaptionIcon />}
                disabled={disabled}
                data-testid="text-doc-image-insert-caption"
                onMouseDown={keepFocus}
                onClick={handleInsertCaption}
              >
                {t["com.myoxus.text-doc.table.caption-insert"]()}
              </Button>
            </Group>
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="small"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.text-doc.image.reset"]()}
                tooltip={t["com.myoxus.text-doc.image.reset"]()}
                data-testid="text-doc-image-reset"
                onMouseDown={keepFocus}
                onClick={handleResetPicture}
              >
                <ResetIcon />
              </IconButton>
              <IconButton
                size="small"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.text-doc.image.delete"]()}
                tooltip={t["com.myoxus.text-doc.image.delete"]()}
                data-testid="text-doc-image-delete"
                onMouseDown={keepFocus}
                onClick={handleDeleteImage}
              >
                <DeleteIcon />
              </IconButton>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>
      </ToolbarScrollGroup>
    </ToolbarRibbonRow>
  );
}
