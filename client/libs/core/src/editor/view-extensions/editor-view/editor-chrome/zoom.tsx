// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { DocService } from "@myoxus/core/modules/doc";
import { EditorService } from "@myoxus/core/modules/editor";
import { useI18n } from "@myoxus/i18n";
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  HandIcon,
  MinusIcon,
  PlusIcon,
  SelectIcon,
  ViewBarIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Button,
  Divider,
  IconButton,
  ToolbarSurface,
  Tooltip,
} from "@myoxus/ui-facade";
import type { EditorZoomControls } from "@virgultum/editor/shared/services";
import type { EditorHost } from "@virgultum/editor/std";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { PresentationAuthoringController } from "./presentation-authoring";
import { isDiagramStudioMeta } from "./diagram-studio/studio-meta";
import { effect } from "@preact/signals-core";
import { DefaultTool } from "@virgultum/editor/blocks/surface";
import { PanTool } from "@virgultum/editor/gfx/pointer";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";

function PresentationSlidePagerControls({ host }: { host: EditorHost }) {
  const t = useI18n();
  const controller = useMemo(
    () => new PresentationAuthoringController(null),
    [],
  );

  useEffect(() => {
    controller.setHost(host);
  }, [controller, host]);

  useEffect(() => {
    return () => controller.dispose();
  }, [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
  );

  if (state.isPresentMode) return null;

  const totalSlides = state.slides.length;
  const activeNumber =
    totalSlides > 0 && state.activeSlideIndex >= 0
      ? state.activeSlideIndex + 1
      : 0;
  const isPan = state.activeTool === "pan";

  return (
    <>
      <IconButton
        variant={!isPan ? "secondary" : "plain"}
        aria-label={t["Select"]()}
        aria-pressed={!isPan}
        tooltip={t["Select"]()}
        data-testid="presentation-tool-select"
        onClick={() => controller.setCanvasTool("default")}
      >
        <SelectIcon />
      </IconButton>
      <IconButton
        variant={isPan ? "secondary" : "plain"}
        aria-label={t["com.myoxus.keyboardShortcuts.hand"]()}
        aria-pressed={isPan}
        tooltip={t["com.myoxus.keyboardShortcuts.hand"]()}
        data-testid="presentation-tool-hand"
        onClick={() => controller.setCanvasTool("pan")}
      >
        <HandIcon />
      </IconButton>
      {totalSlides > 0 && (
        <>
          <Divider orientation="vertical" />
          <IconButton
            variant="plain"
            aria-label={t["com.myoxus.editor.presentation.previous"]()}
            tooltip={t["com.myoxus.editor.presentation.previous"]()}
            disabled={activeNumber <= 1}
            data-testid="presentation-pager-prev"
            onClick={() => controller.stepSlide(-1)}
          >
            <ChevronLeftIcon />
          </IconButton>
          <Tooltip content={t["com.myoxus.presentation.toolbar.fit-slide"]()}>
            <Button
              variant="plain"
              aria-label={`${activeNumber} / ${totalSlides} — ${t["com.myoxus.presentation.toolbar.fit-slide"]()}`}
              data-testid="presentation-pager-current"
              onClick={() => controller.fitSlide()}
            >
              {`${activeNumber} / ${totalSlides}`}
            </Button>
          </Tooltip>
          <IconButton
            variant="plain"
            aria-label={t["com.myoxus.editor.presentation.next"]()}
            tooltip={t["com.myoxus.editor.presentation.next"]()}
            disabled={activeNumber >= totalSlides}
            data-testid="presentation-pager-next"
            onClick={() => controller.stepSlide(1)}
          >
            <ChevronRightIcon />
          </IconButton>
        </>
      )}
      <Divider orientation="vertical" />
    </>
  );
}

function DiagramCanvasToolControls({ host }: { readonly host: EditorHost }) {
  const t = useI18n();
  const [isPan, setIsPan] = useState(false);

  useEffect(() => {
    try {
      const gfx = host.std.get(GfxControllerIdentifier);
      return effect(() => {
        setIsPan(gfx.tool.currentToolName$.value === "pan");
      });
    } catch {
      return;
    }
  }, [host]);

  const setTool = (mode: "default" | "pan") => {
    try {
      const gfx = host.std.get(GfxControllerIdentifier);
      if (mode === "pan") {
        gfx.tool.setTool(PanTool);
      } else {
        gfx.tool.setTool(DefaultTool);
      }
    } catch {
      // Ignore if host is unmounting.
    }
  };

  return (
    <>
      <IconButton
        variant={!isPan ? "secondary" : "plain"}
        aria-label={t["Select"]()}
        aria-pressed={!isPan}
        tooltip={t["Select"]()}
        data-testid="flowchart-tool-select"
        onClick={() => setTool("default")}
      >
        <SelectIcon />
      </IconButton>
      <IconButton
        variant={isPan ? "secondary" : "plain"}
        aria-label={t["com.myoxus.keyboardShortcuts.hand"]()}
        aria-pressed={isPan}
        tooltip={t["com.myoxus.keyboardShortcuts.hand"]()}
        data-testid="flowchart-tool-hand"
        onClick={() => setTool("pan")}
      >
        <HandIcon />
      </IconButton>
      <Divider orientation="vertical" />
    </>
  );
}

export function EditorZoom({ controls }: { controls: EditorZoomControls }) {
  const { zoom, locked, visible } = useSyncExternalStore(
    controls.subscribe,
    controls.getSnapshot,
  );
  const docService = useServiceOptional(DocService);
  const editorService = useServiceOptional(EditorService);
  const primaryMode = useLiveData(docService?.doc.primaryMode$);
  const docMeta = useLiveData(docService?.doc.meta$);
  const editorContainer = useLiveData(editorService?.editor.editorContainer$);
  const t = useI18n();
  if (!visible) return null;
  const percentage = new Intl.NumberFormat(t.language, {
    style: "percent",
    maximumFractionDigits: 0,
  }).format(zoom);
  const presentationHost =
    primaryMode === "presentation" ? (editorContainer?.host ?? null) : null;
  const diagramHost =
    !presentationHost && isDiagramStudioMeta(docMeta)
      ? (editorContainer?.host ?? null)
      : null;
  return (
    <ToolbarSurface
      compact
      justify="center"
      role="group"
      onPointerDown={(event) => event.stopPropagation()}
      onDoubleClick={(event) => event.stopPropagation()}
    >
      {presentationHost ? (
        <PresentationSlidePagerControls host={presentationHost} />
      ) : diagramHost ? (
        <DiagramCanvasToolControls host={diagramHost} />
      ) : null}
      <IconButton
        icon={<ViewBarIcon />}
        tooltip={t["com.myoxus.editor.zoom.fit-to-screen"]()}
        disabled={locked}
        onClick={controls.fit}
      />
      <IconButton
        icon={<MinusIcon />}
        tooltip={t["Zoom out"]()}
        disabled={locked}
        onClick={() => controls.step(-1)}
      />
      <Tooltip content={t["com.myoxus.keyboardShortcuts.zoomTo100"]()}>
        <Button
          variant="plain"
          aria-label={`${percentage} — ${t["com.myoxus.keyboardShortcuts.zoomTo100"]()}`}
          disabled={locked}
          onClick={() => controls.setZoom(1)}
        >
          {percentage}
        </Button>
      </Tooltip>
      <IconButton
        icon={<PlusIcon />}
        tooltip={t["Zoom in"]()}
        disabled={locked}
        onClick={() => controls.step(1)}
      />
    </ToolbarSurface>
  );
}
