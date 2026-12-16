// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { useI18n } from "@myoxus/i18n";
import {
  CodeBlockIcon,
  DownloadIcon,
  LayoutTemplateIcon,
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
  type ComponentProps,
  type MouseEvent,
  type ReactNode,
  useState,
} from "react";
import type { DiagramSourceApplyResult } from "./base-controller";

export function keepEditorFocus(event: MouseEvent) {
  event.preventDefault();
}

export function blurTarget(event: MouseEvent<HTMLElement>) {
  event.currentTarget.blur();
}

export type DiagramStudioTemplateOption = {
  readonly id: string;
  readonly label: string;
  readonly source: string;
};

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
  width = 368,
}: {
  readonly title: string;
  readonly items: readonly DiagramStudioGalleryItem[];
  readonly onPick: (id: string) => void;
  readonly testIdPrefix: string;
  readonly width?: number;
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
  readonly templates: readonly DiagramStudioTemplateOption[];
  readonly onLoadTemplate: (source: string) => void;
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
  templates,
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
  const sourceOpen = controlledSourceOpen ?? internalSourceOpen;
  const setSourceOpen = (next: boolean) => {
    setInternalSourceOpen(next);
    onSourceOpenChange?.(next);
  };
  const [sourceDraft, setSourceDraft] = useState("");
  const [sourceError, setSourceError] = useState<string | null>(null);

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
          {!readonly && templates.length > 0 && (
            <Menu
              contentOptions={{ align: "end" }}
              items={templates.map((entry) => (
                <MenuItem
                  key={entry.id}
                  data-testid={`${testIdPrefix}-template-${entry.id}`}
                  onClick={() => onLoadTemplate(entry.source)}
                >
                  {entry.label}
                </MenuItem>
              ))}
            >
              <IconButton
                variant="plain"
                size="default"
                aria-label={t["com.myoxus.flowchart.toolbar.load-template"]()}
                tooltip={t["com.myoxus.flowchart.toolbar.load-template"]()}
                tooltipOptions={{ side: "bottom" }}
                data-testid={`${testIdPrefix}-ribbon-templates`}
                onMouseDown={keepEditorFocus}
              >
                <LayoutTemplateIcon />
              </IconButton>
            </Menu>
          )}

          <Popover
            opened={sourceOpen}
            onChange={(next) => {
              setSourceOpen(next);
              if (next) {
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
                w={400}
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
