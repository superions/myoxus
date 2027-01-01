// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  CodeIcon,
  CommentIcon,
  EditIcon,
  EyeIcon,
  MinusIcon,
  PageIcon,
  PlusIcon,
  PrinterIcon,
  RulerPanelIcon,
  SearchIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Group,
  IconButton,
  Menu,
  MenuItem,
  Stack,
  ToolbarRibbonGroup,
  ToolbarRibbonRow,
  ToolbarRibbonSelect,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import {
  getWordDocObjects,
  toPlainObject,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

export const WORD_DOC_ZOOM_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;

export interface WordDocViewRibbonProps {
  readonly session: WordDocSession;
  readonly viewMode: "edit" | "print";
  readonly viewSwitching?: boolean;
  readonly onViewModeChange?: (next: "edit" | "print") => void;
  readonly showRuler: boolean;
  readonly onToggleRuler?: () => void;
  readonly showPageGuides: boolean;
  readonly onTogglePageGuides?: () => void;
  readonly showFieldCodes?: boolean;
  readonly onToggleFieldCodes?: () => void;
  readonly showComments?: boolean;
  readonly onToggleShowComments?: (next: boolean) => void;
  readonly zoom?: number;
  readonly isFitWidth?: boolean;
  readonly onZoomChange?: (next: number) => void;
  readonly printBusy?: boolean;
  readonly onOpenFindReplaceSidecard?: () => void;
  readonly onPrint?: () => void;
}

function hasAnyWordFields(session: WordDocSession): boolean {
  const objects = getWordDocObjects(session.ydoc);
  if (!objects) return false;
  let found = false;
  objects.forEach((raw) => {
    if (found) return;
    const plain = toPlainObject(raw);
    if (plain?.type === "field" || plain?.type === "fieldStart") {
      found = true;
    }
  });
  return found;
}

/**
 * WordCraft Studio **View / Ansicht** ribbon tab (`WD-12`):
 * - **Views**: live Edit ↔ Print Preview switch.
 * - **Show**: Ruler toggle, Page Guides toggle, pure view-local Field codes
 *   (`Shift+F9`), and Show Comments toggle (default OFF).
 * - **Zoom**: physical CSS sizing zoom (`50%`–`200%`, never `transform: scale`).
 * - **Print & Find**: high-DPI WordCraft Print (`Ctrl/Cmd+P`) and Find sidecard.
 */
export function WordDocViewRibbon({
  session,
  viewMode,
  viewSwitching = false,
  onViewModeChange,
  showRuler,
  onToggleRuler,
  showPageGuides,
  onTogglePageGuides,
  showFieldCodes = false,
  onToggleFieldCodes,
  showComments = false,
  onToggleShowComments,
  zoom = 1,
  isFitWidth = false,
  onZoomChange,
  printBusy = false,
  onOpenFindReplaceSidecard,
  onPrint,
}: WordDocViewRibbonProps) {
  const t = useI18n();
  const [docTick, setDocTick] = useState(0);
  const [zoomMenuOpen, setZoomMenuOpen] = useState(false);

  useEffect(() => {
    return session.subscribe(() => {
      setDocTick((v) => v + 1);
    });
  }, [session]);

  const hasFields = useMemo(() => {
    void docTick;
    return hasAnyWordFields(session);
  }, [docTick, session]);

  const keepEditorFocus = useCallback((event: ReactMouseEvent<HTMLElement>) => {
    event.preventDefault();
  }, []);

  const isPrintMode = viewMode === "print";

  const stepZoom = useCallback(
    (delta: -1 | 1) => {
      if (!onZoomChange) return;
      const anchorZoom = isPrintMode && isFitWidth ? 1 : zoom;
      let nearestIdx = 0;
      let bestDist = Infinity;
      WORD_DOC_ZOOM_STEPS.forEach((step, idx) => {
        const dist = Math.abs(step - anchorZoom);
        if (dist < bestDist) {
          bestDist = dist;
          nearestIdx = idx;
        }
      });
      const nextIdx = Math.max(
        0,
        Math.min(WORD_DOC_ZOOM_STEPS.length - 1, nearestIdx + delta),
      );
      onZoomChange(WORD_DOC_ZOOM_STEPS[nextIdx]!);
    },
    [isFitWidth, isPrintMode, onZoomChange, zoom],
  );

  const fieldToggleDisabled = isPrintMode || !onToggleFieldCodes || !hasFields;
  const zoomDisplayLabel =
    isPrintMode && isFitWidth
      ? t["com.myoxus.word-doc.print.fit-width"]()
      : `${Math.round(zoom * 100)}%`;

  return (
    <ToolbarRibbonRow>
      <ToolbarScrollGroup>
        {/* Group 1: Views (Edit <-> Print Preview) */}
        <ToolbarRibbonGroup
          label={t["com.myoxus.word-doc.ribbon.view.group.views"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap" align="center">
              <Button
                size="compact"
                variant={viewMode === "edit" ? "primary" : "plain"}
                prefix={<EditIcon />}
                aria-pressed={viewMode === "edit"}
                disabled={!onViewModeChange}
                data-testid="word-doc-view-mode-edit"
                onMouseDown={keepEditorFocus}
                onClick={() => onViewModeChange?.("edit")}
              >
                {t["com.myoxus.editor.editing-mode.short"]()}
              </Button>
            </Group>
            <Group gap="2xs" wrap="nowrap" align="center">
              <Button
                size="compact"
                variant={viewMode === "print" ? "primary" : "plain"}
                prefix={<EyeIcon />}
                aria-pressed={viewMode === "print"}
                aria-busy={viewSwitching}
                disabled={!onViewModeChange || viewSwitching}
                data-testid="word-doc-view-mode-print"
                onMouseDown={keepEditorFocus}
                onClick={() => onViewModeChange?.("print")}
              >
                {t["com.myoxus.word-doc.view.print-preview"]()}
              </Button>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        {/* Group 2: Show (Ruler, Page Guides, Field Codes, Show Comments) */}
        <ToolbarRibbonGroup
          label={t["com.myoxus.word-doc.ribbon.view.group.show"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap" align="center">
              <Button
                size="compact"
                variant={showRuler ? "secondary" : "plain"}
                prefix={<RulerPanelIcon />}
                aria-pressed={showRuler}
                disabled={isPrintMode || !onToggleRuler}
                data-testid="word-doc-view-toggle-ruler"
                onMouseDown={keepEditorFocus}
                onClick={() => onToggleRuler?.()}
              >
                {t["com.myoxus.word-doc.status.ruler"]()}
              </Button>
              <Button
                size="compact"
                variant={showPageGuides ? "secondary" : "plain"}
                prefix={<PageIcon />}
                aria-pressed={showPageGuides}
                disabled={isPrintMode || !onTogglePageGuides}
                data-testid="word-doc-view-toggle-page-guides"
                onMouseDown={keepEditorFocus}
                onClick={() => onTogglePageGuides?.()}
              >
                {t["com.myoxus.word-doc.status.page-guides"]()}
              </Button>
            </Group>
            <Group gap="2xs" wrap="nowrap" align="center">
              <Button
                size="compact"
                variant={showFieldCodes ? "secondary" : "plain"}
                prefix={<CodeIcon />}
                aria-pressed={showFieldCodes}
                disabled={fieldToggleDisabled}
                tooltip={t["com.myoxus.word-doc.fields.code-toggle"]()}
                data-testid="word-doc-view-toggle-field-codes"
                onMouseDown={keepEditorFocus}
                onClick={() => onToggleFieldCodes?.()}
              >
                {t["com.myoxus.word-doc.view.field-codes"]()}
              </Button>
              <Button
                size="compact"
                variant={showComments ? "secondary" : "plain"}
                prefix={<CommentIcon />}
                aria-pressed={showComments}
                disabled={!onToggleShowComments}
                data-testid="word-doc-view-toggle-comments"
                onMouseDown={keepEditorFocus}
                onClick={() => onToggleShowComments?.(!showComments)}
              >
                {t["com.myoxus.word-doc.print.show-comments"]()}
              </Button>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        {/* Group 3: Zoom (Physical CSS Sizing, never transform: scale) */}
        <ToolbarRibbonGroup
          label={t["com.myoxus.word-doc.ribbon.view.group.zoom"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap" align="center">
              <IconButton
                size="xs"
                variant="plain"
                aria-label={t["Zoom out"]()}
                tooltip={t["Zoom out"]()}
                disabled={
                  !onZoomChange ||
                  (!(isPrintMode && isFitWidth) &&
                    zoom <= WORD_DOC_ZOOM_STEPS[0])
                }
                data-testid="word-doc-view-zoom-out"
                icon={<MinusIcon />}
                onMouseDown={keepEditorFocus}
                onClick={() => stepZoom(-1)}
              />
              <Menu
                rootOptions={{
                  open: zoomMenuOpen,
                  onOpenChange: setZoomMenuOpen,
                }}
                items={
                  <>
                    {WORD_DOC_ZOOM_STEPS.map((step) => {
                      const pct = Math.round(step * 100);
                      return (
                        <MenuItem
                          key={pct}
                          checked={
                            !(isPrintMode && isFitWidth) &&
                            Math.abs(zoom - step) < 0.01
                          }
                          data-testid={`word-doc-view-zoom-option-${pct}`}
                          onSelect={() => onZoomChange?.(step)}
                        >
                          {`${pct}%`}
                        </MenuItem>
                      );
                    })}
                  </>
                }
              >
                <ToolbarRibbonSelect
                  aria-label={`${t["com.myoxus.word-doc.print.zoom-label"]()} · ${zoomDisplayLabel}`}
                  disabled={!onZoomChange}
                  data-testid="word-doc-view-zoom-select"
                  onMouseDown={keepEditorFocus}
                >
                  {zoomDisplayLabel}
                </ToolbarRibbonSelect>
              </Menu>
              <IconButton
                size="xs"
                variant="plain"
                aria-label={t["Zoom in"]()}
                tooltip={t["Zoom in"]()}
                disabled={
                  !onZoomChange ||
                  (!(isPrintMode && isFitWidth) &&
                    zoom >=
                      WORD_DOC_ZOOM_STEPS[WORD_DOC_ZOOM_STEPS.length - 1]!)
                }
                data-testid="word-doc-view-zoom-in"
                icon={<PlusIcon />}
                onMouseDown={keepEditorFocus}
                onClick={() => stepZoom(1)}
              />
            </Group>
            <Group gap="2xs" wrap="nowrap" align="center">
              <Button
                size="compact"
                variant="plain"
                disabled={
                  !onZoomChange ||
                  (!(isPrintMode && isFitWidth) && Math.abs(zoom - 1) < 0.01)
                }
                data-testid="word-doc-view-zoom-reset"
                onMouseDown={keepEditorFocus}
                onClick={() => onZoomChange?.(1)}
              >
                100%
              </Button>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        {/* Group 4: Print & Find */}
        <ToolbarRibbonGroup
          label={t["com.myoxus.word-doc.ribbon.view.group.print"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap" align="center">
              <Button
                size="compact"
                variant="plain"
                prefix={<PrinterIcon />}
                disabled={!onPrint || printBusy}
                aria-busy={printBusy}
                tooltip={t["com.myoxus.word-doc.view.print-shortcut"]()}
                data-testid="word-doc-view-print"
                onMouseDown={keepEditorFocus}
                onClick={() => onPrint?.()}
              >
                {t["com.myoxus.export.print"]()}
              </Button>
            </Group>
            <Group gap="2xs" wrap="nowrap" align="center">
              <Button
                size="compact"
                variant="plain"
                prefix={<SearchIcon />}
                disabled={!onOpenFindReplaceSidecard}
                data-testid="word-doc-view-find"
                onMouseDown={keepEditorFocus}
                onClick={() => onOpenFindReplaceSidecard?.()}
              >
                {t["com.myoxus.common.search"]()}
              </Button>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>
      </ToolbarScrollGroup>
    </ToolbarRibbonRow>
  );
}
