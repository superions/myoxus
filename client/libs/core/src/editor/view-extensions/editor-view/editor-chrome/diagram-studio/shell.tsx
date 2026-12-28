// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { DiagramTemplatePickerPopover } from "@myoxus/core/modules/template-doc";
import { useI18n } from "@myoxus/i18n";
import {
  CodeBlockIcon,
  DownloadIcon,
  RedoIcon,
  UndoIcon,
  ViewBarIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Divider,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MyoxusText,
  Notice,
  Popover,
  PopoverContent,
  PopoverTarget,
  SimpleGrid,
  Stack,
  Textarea,
  ToolbarRibbon,
  ToolbarRibbonRow,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import {
  isBlankMermaidSource,
  prepareMermaidFamilySource,
  type MermaidProductDiagramType,
} from "@virgultum/block-mermaid";
import {
  type ComponentProps,
  type CSSProperties,
  type MouseEvent,
  type ReactNode,
  useMemo,
  useState,
} from "react";
import type { DiagramSourceApplyResult } from "./base-controller";
import { DIAGRAM_POPOVER_WIDTH } from "./popover-widths";

export function keepEditorFocus(event: MouseEvent) {
  event.preventDefault();
}

export function blurTarget(event: MouseEvent<HTMLElement>) {
  event.currentTarget.blur();
}

export type DiagramStudioGalleryItem = {
  readonly id: string;
  readonly label: string;
  readonly icon?: ComponentProps<typeof Button>["prefix"];
  readonly active?: boolean;
  readonly disabled?: boolean;
};

/**
 * Shared 2-column visual gallery used inside Diagram Studio Row 1 & Row 2
 * popovers. Keeps icons and labels aligned on clean vertical rails without
 * ellipsis clipping.
 */
export function DiagramStudioGalleryGrid({
  title,
  items,
  onPick,
  testIdPrefix,
  width = DIAGRAM_POPOVER_WIDTH.gallery,
}: {
  readonly title: string;
  readonly items: readonly DiagramStudioGalleryItem[];
  readonly onPick: (id: string) => void;
  readonly testIdPrefix: string;
  readonly width?: CSSProperties["width"];
}) {
  return (
    <Stack gap="xs" w={width} data-testid={testIdPrefix}>
      <MyoxusText
        component="span"
        tone="secondary"
        typographySlot="caption"
        fallbackSlot="body-small"
      >
        {title}
      </MyoxusText>
      <SimpleGrid cols={2} spacing="2xs">
        {items.map((item) => (
          <Button
            key={item.id}
            block
            justifyContent="flex-start"
            variant={item.active ? "secondary" : "plain"}
            size="small"
            disabled={item.disabled}
            prefix={item.icon}
            data-testid={`${testIdPrefix}-item-${item.id}`}
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              onPick(item.id);
            }}
          >
            <MyoxusText component="span" truncate fallbackSlot="body-small">
              {item.label}
            </MyoxusText>
          </Button>
        ))}
      </SimpleGrid>
    </Stack>
  );
}

export interface DiagramStudioShellProps {
  readonly ariaLabel: string;
  readonly toolbarTestId: string;
  readonly testIdPrefix: string;
  readonly readonly: boolean;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly onUndo: () => void;
  readonly onRedo: () => void;
  readonly source: string;
  readonly onApplySource: (nextSource: string) => DiagramSourceApplyResult;
  readonly diagramType: MermaidProductDiagramType;
  readonly hasExistingContent?: boolean;
  readonly onLoadTemplate: (
    source: string,
  ) => boolean | void | Promise<boolean | void>;
  readonly onExportMmd: () => void;
  readonly onExportSvg: () => void;
  readonly onFit: () => void;
  readonly primaryTools: ReactNode;
  readonly secondaryTools: ReactNode;
  readonly showBlankHint?: boolean;
  readonly blankHint?: string;
  readonly onOpenSharedPopover?: () => void;
  readonly sourceOpen?: boolean;
  readonly onSourceOpenChange?: (open: boolean) => void;
}

/**
 * Unified two-row Edgeless Diagram Studio Chrome shared by Flowchart and all
 * Wave 1 & Wave 2 Mermaid Diagram Studios.
 *
 * Row 1: Undo/Redo + family-specific creation & layout tools + right-pinned
 * Templates Pack, live editable Mermaid Source popover, Export (`.mmd`/`.svg`),
 * and Fit to screen.
 *
 * Row 2: Contextual selection inspector supplied by the active studio family,
 * plus an unobtrusive blank-canvas hint when the diagram starts empty.
 */
export function DiagramStudioShell({
  ariaLabel,
  toolbarTestId,
  testIdPrefix,
  readonly,
  canUndo,
  canRedo,
  onUndo,
  onRedo,
  source,
  onApplySource,
  diagramType,
  hasExistingContent,
  onLoadTemplate,
  onExportMmd,
  onExportSvg,
  onFit,
  primaryTools,
  secondaryTools,
  showBlankHint = false,
  blankHint,
  onOpenSharedPopover,
  sourceOpen: controlledSourceOpen,
  onSourceOpenChange,
}: DiagramStudioShellProps) {
  const t = useI18n();
  const [internalSourceOpen, setInternalSourceOpen] = useState(false);
  const [templatesOpen, setTemplatesOpen] = useState(false);
  const sourceOpen = controlledSourceOpen ?? internalSourceOpen;
  const setSourceOpen = (next: boolean) => {
    setInternalSourceOpen(next);
    onSourceOpenChange?.(next);
  };
  const [sourceDraft, setSourceDraft] = useState("");
  const [sourceError, setSourceError] = useState<string | null>(null);
  const resolvedHasExistingContent = useMemo(() => {
    if (hasExistingContent !== undefined) return hasExistingContent;
    return !isBlankMermaidSource(source, diagramType);
  }, [diagramType, hasExistingContent, source]);

  return (
    <ToolbarRibbon aria-label={ariaLabel} data-testid={toolbarTestId}>
      <ToolbarRibbonRow
        band="primary"
        data-testid={`${testIdPrefix}-ribbon-row-primary`}
      >
        <ToolbarScrollGroup>
          {!readonly && (
            <>
              <IconButton
                variant="plain"
                size="default"
                disabled={!canUndo}
                aria-label={t["com.myoxus.keyboardShortcuts.undo"]()}
                tooltip={t["com.myoxus.keyboardShortcuts.undo"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid={`${testIdPrefix}-ribbon-undo`}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  onUndo();
                }}
              >
                <UndoIcon />
              </IconButton>
              <IconButton
                variant="plain"
                size="default"
                disabled={!canRedo}
                aria-label={t["com.myoxus.keyboardShortcuts.redo"]()}
                tooltip={t["com.myoxus.keyboardShortcuts.redo"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid={`${testIdPrefix}-ribbon-redo`}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  onRedo();
                }}
              >
                <RedoIcon />
              </IconButton>
              <Divider orientation="vertical" />
              {primaryTools}
            </>
          )}
        </ToolbarScrollGroup>

        <Divider orientation="vertical" />
        <Group gap="2xs" wrap="nowrap">
          {!readonly && (
            <DiagramTemplatePickerPopover
              format="mermaid"
              diagramType={diagramType}
              triggerVariant="icon"
              position="bottom-end"
              preserveFocus
              hideWhenEmpty
              hasExistingContent={resolvedHasExistingContent}
              disabled={readonly}
              testId={`${testIdPrefix}-ribbon-templates`}
              open={templatesOpen}
              onOpenChange={(open) => {
                if (open) {
                  onOpenSharedPopover?.();
                  setSourceOpen(false);
                }
                setTemplatesOpen(open);
              }}
              onSelectTemplate={async ({ source: nextSource }) => {
                await prepareMermaidFamilySource(nextSource);
                const applied = await onLoadTemplate(nextSource);
                if (applied === false) {
                  throw new Error("DIAGRAM_TEMPLATE_APPLY_FAILED");
                }
              }}
            />
          )}

          <Popover
            opened={sourceOpen}
            onChange={(next) => {
              setSourceOpen(next);
              if (next) {
                setTemplatesOpen(false);
                setSourceDraft(source);
                setSourceError(null);
              }
            }}
            position="bottom-end"
            fitViewport
          >
            <PopoverTarget>
              <Button
                variant={sourceOpen ? "secondary" : "plain"}
                size="default"
                prefix={<CodeBlockIcon />}
                aria-label={t["com.myoxus.flowchart.toolbar.source"]()}
                tooltip={
                  sourceOpen
                    ? undefined
                    : t["com.myoxus.flowchart.toolbar.source"]()
                }
                tooltipOptions={{ side: "bottom" }}
                data-testid={`${testIdPrefix}-ribbon-source`}
                onMouseDown={keepEditorFocus}
                onClick={(event) => {
                  blurTarget(event);
                  const next = !sourceOpen;
                  onOpenSharedPopover?.();
                  setTemplatesOpen(false);
                  if (next) {
                    setSourceDraft(source);
                    setSourceError(null);
                  }
                  setSourceOpen(next);
                }}
              >
                {t["com.myoxus.flowchart.toolbar.source"]()}
              </Button>
            </PopoverTarget>
            <PopoverContent>
              <Stack
                gap="xs"
                w={DIAGRAM_POPOVER_WIDTH.source}
                data-testid={`${testIdPrefix}-source-popover`}
              >
                <MyoxusText tone="secondary" typographySlot="caption">
                  {t["com.myoxus.flowchart.toolbar.source"]()}
                </MyoxusText>
                <Textarea
                  autosize
                  minRows={6}
                  maxRows={14}
                  readOnly={readonly}
                  value={sourceDraft}
                  onChange={(value) => {
                    setSourceDraft(value);
                    setSourceError(null);
                  }}
                  data-testid={`${testIdPrefix}-source-textarea`}
                />
                {sourceError && <Notice tone="error" title={sourceError} />}
                {!readonly && (
                  <Group justify="flex-end" gap="xs">
                    <Button
                      variant="primary"
                      size="small"
                      data-testid={`${testIdPrefix}-source-apply`}
                      onClick={() => {
                        const res = onApplySource(sourceDraft);
                        if (res.ok) {
                          setSourceError(null);
                          setSourceOpen(false);
                        } else {
                          setSourceError(res.error);
                        }
                      }}
                    >
                      {t["com.myoxus.flowchart.toolbar.source-apply"]()}
                    </Button>
                  </Group>
                )}
              </Stack>
            </PopoverContent>
          </Popover>

          <Menu
            contentOptions={{ align: "end" }}
            items={
              <>
                <MenuItem
                  data-testid={`${testIdPrefix}-export-mmd`}
                  onClick={onExportMmd}
                >
                  Mermaid (.mmd)
                </MenuItem>
                <MenuItem
                  data-testid={`${testIdPrefix}-export-svg`}
                  onClick={onExportSvg}
                >
                  SVG (.svg)
                </MenuItem>
              </>
            }
          >
            <IconButton
              variant="plain"
              size="default"
              aria-label={t["Export"]()}
              tooltip={t["Export"]()}
              tooltipOptions={{ side: "bottom" }}
              data-testid={`${testIdPrefix}-ribbon-export`}
              onMouseDown={keepEditorFocus}
            >
              <DownloadIcon />
            </IconButton>
          </Menu>

          <IconButton
            variant="plain"
            size="default"
            aria-label={t["com.myoxus.flowchart.toolbar.fit-diagram"]()}
            tooltip={t["com.myoxus.flowchart.toolbar.fit-diagram"]()}
            tooltipOptions={{ side: "bottom" }}
            data-testid={`${testIdPrefix}-ribbon-fit`}
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              onFit();
            }}
          >
            <ViewBarIcon />
          </IconButton>
        </Group>
      </ToolbarRibbonRow>

      {!readonly && (
        <ToolbarRibbonRow
          band="secondary"
          data-testid={`${testIdPrefix}-ribbon-row-formatting`}
        >
          <ToolbarScrollGroup>
            {secondaryTools}
            {showBlankHint && blankHint && (
              <>
                <Divider orientation="vertical" />
                <Badge
                  tone="neutral"
                  data-testid={`${testIdPrefix}-ribbon-blank-hint`}
                >
                  {blankHint}
                </Badge>
              </>
            )}
          </ToolbarScrollGroup>
        </ToolbarRibbonRow>
      )}
    </ToolbarRibbon>
  );
}
