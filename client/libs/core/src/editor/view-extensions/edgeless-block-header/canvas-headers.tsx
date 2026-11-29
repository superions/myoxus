// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { useSharingUrl } from "@myoxus/core/components/hooks/myoxus/use-share-url";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { EditorService } from "@myoxus/core/modules/editor";
import { useInsidePeekView } from "@myoxus/core/modules/peek-view";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { extractEmojiIcon, stopPropagation } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowDownSmallIcon,
  CenterPeekIcon,
  ExpandFullIcon,
  InformationIcon,
  LinkIcon,
  LinkedPageIcon,
  OpenInNewIcon,
  SplitViewIcon,
  ToggleDownIcon,
  ToggleRightIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import {
  Button,
  CanvasOverlayTitleIcon,
  CanvasOverlayTitleSlot,
  CanvasOverlayTitleText,
  CanvasOverlayToolbar,
  IconButton,
  InlineEdit,
  Menu,
  MenuItem,
} from "@myoxus/ui-facade";
import { batch } from "@preact/signals-core";
import {
  type MermaidBlockComponent,
  mermaidMessages,
  resolveMermaidEffectiveBlockTitle,
} from "@virgultum/block-mermaid";
import type { EmbedSyncedDocModel } from "@virgultum/core/models";
import type { BlockStdScope } from "@virgultum/core/runtime";
import { EmbedSyncedDocBlockComponent } from "@virgultum/editor/blocks/embed-doc";
import { isPeekable, peek } from "@virgultum/editor/components/peek";
import { Bound } from "@virgultum/editor/global/gfx";
import type {
  DocMode,
  MermaidBlockModel,
  NoteBlockModel,
} from "@virgultum/editor/model";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

import { EDGELESS_BLOCK_HEADER_COLLAPSED_HEIGHT } from "./geometry";

interface HeaderBarLayoutProps {
  readonly barTestId?: string;
  readonly stopPointerDown?: boolean;
  readonly collapsed: boolean;
  readonly collapseDisabled?: boolean;
  readonly collapseTooltip: string;
  readonly collapseTestId: string;
  readonly foldDataAttr?: boolean;
  readonly onToggleCollapse: () => void;
  readonly titleSlot: ReactNode;
  readonly middleActions: ReactNode;
  readonly docId: string;
  readonly showInfoButton?: boolean;
  readonly infoTestId: string;
  readonly onInfoTrack?: () => void;
  readonly linkBlockId?: string;
  readonly linkMode?: DocMode;
  readonly linkTestId: string;
  readonly onLinkTrack?: () => void;
}

/** Shared Mantine/Facade toolbar skeleton for canvas note and synced-doc headers. */
function CanvasBlockHeaderBar(props: HeaderBarLayoutProps) {
  const { docId, onInfoTrack, onLinkTrack, linkMode, linkBlockId } = props;
  const t = useI18n();
  const dialogs = useService(WorkspaceDialogService);
  const workspaceId = useService(WorkspaceService).workspace.id;
  const { onClickCopyLink } = useSharingUrl({
    workspaceId,
    pageId: docId,
  });

  const handleOpenInfo = useCallback(() => {
    onInfoTrack?.();
    dialogs.open("doc-info", { docId });
  }, [dialogs, docId, onInfoTrack]);

  const handleCopyLink = useCallback(() => {
    onLinkTrack?.();
    onClickCopyLink(linkMode, linkBlockId ? [linkBlockId] : undefined);
  }, [linkBlockId, linkMode, onClickCopyLink, onLinkTrack]);

  const chevronIcon = props.collapsed ? (
    <ToggleRightIcon />
  ) : (
    <ToggleDownIcon />
  );

  return (
    <CanvasOverlayToolbar
      data-testid={props.barTestId}
      onPointerDown={props.stopPointerDown ? stopPropagation : undefined}
    >
      <IconButton
        data-testid={props.collapseTestId}
        data-folded={props.foldDataAttr}
        disabled={props.collapseDisabled}
        tooltip={props.collapseTooltip}
        onClick={props.onToggleCollapse}
        icon={chevronIcon}
      />

      {props.titleSlot}
      {props.middleActions}

      {props.showInfoButton !== false && (
        <IconButton
          tooltip={t["com.myoxus.page-properties.page-info.view"]()}
          data-testid={props.infoTestId}
          onClick={handleOpenInfo}
        >
          <InformationIcon />
        </IconButton>
      )}

      <IconButton
        tooltip={t["com.myoxus.share-menu.copy"]()}
        data-testid={props.linkTestId}
        onClick={handleCopyLink}
      >
        <LinkIcon />
      </IconButton>
    </CanvasOverlayToolbar>
  );
}

function findSoloMermaidBlock(
  note: NoteBlockModel,
): MermaidBlockModel | undefined {
  if (note.children.length !== 1) return undefined;
  const firstChild = note.children[0];
  return firstChild?.flavour === "myoxus:mermaid"
    ? (firstChild as MermaidBlockModel)
    : undefined;
}

function useTrackedMermaidTitle(note: NoteBlockModel) {
  const [diagram, setDiagram] = useState<MermaidBlockModel | undefined>(() =>
    findSoloMermaidBlock(note),
  );
  const [diagramTitle, setDiagramTitle] = useState<string>(() => {
    const found = findSoloMermaidBlock(note);
    return found ? resolveMermaidEffectiveBlockTitle(found.props) : "";
  });

  useEffect(() => {
    const sync = () => setDiagram(findSoloMermaidBlock(note));
    sync();
    const sub = note.store.slots.blockUpdated.subscribe(sync);
    return () => sub.unsubscribe();
  }, [note]);

  useEffect(() => {
    if (!diagram) return;
    const recompute = () =>
      setDiagramTitle(resolveMermaidEffectiveBlockTitle(diagram.props));
    const ySource = diagram.props.source.yText;
    const yTitle = diagram.props.title.yText;
    ySource.observe(recompute);
    yTitle.observe(recompute);
    const sub = diagram.propsUpdated.subscribe(recompute);
    recompute();
    return () => {
      ySource.unobserve(recompute);
      yTitle.unobserve(recompute);
      sub.unsubscribe();
    };
  }, [diagram]);

  return { diagram, diagramTitle };
}

function resolveNoteCollapseState(
  edgelessProps: NoteBlockModel["props"]["edgeless"],
): boolean {
  const { collapse, collapsedHeight } = edgelessProps;
  if (!collapse || collapsedHeight === undefined) return false;
  return Math.abs(collapsedHeight - EDGELESS_BLOCK_HEADER_COLLAPSED_HEIGHT) < 1;
}

function applyNoteCollapseState(
  noteBlock: NoteBlockModel,
  shouldCollapse: boolean,
  clearSelection?: () => void,
): void {
  const edgeless = noteBlock.props.edgeless;
  noteBlock.store.transact(() => {
    if (!shouldCollapse) {
      edgeless.collapse = false;
      return;
    }
    const nextBound = Bound.deserialize(noteBlock.props.xywh);
    const scaleFactor = edgeless.scale ?? 1;
    nextBound.h = EDGELESS_BLOCK_HEADER_COLLAPSED_HEIGHT * scaleFactor;
    Object.assign(edgeless, {
      collapse: true,
      collapsedHeight: EDGELESS_BLOCK_HEADER_COLLAPSED_HEIGHT,
    });
    noteBlock.props.xywh = nextBound.serialize();
    clearSelection?.();
  });
}

function applySyncedDocFoldState(docModel: EmbedSyncedDocModel): void {
  const props = docModel.props;
  docModel.store.captureSync();
  batch(() => {
    const bounds = docModel.elementBound;
    const restoring = docModel.isFolded;
    const nextHeight = restoring
      ? (props.preFoldHeight$.peek() ?? 1)
      : EDGELESS_BLOCK_HEADER_COLLAPSED_HEIGHT * (props.scale ?? 1);
    props.preFoldHeight$.value = restoring ? 0 : bounds.h;
    props.xywh$.value = new Bound(
      bounds.x,
      bounds.y,
      bounds.w,
      nextHeight,
    ).serialize();
  });
}

function useCanvasNoteFold(noteBlock: NoteBlockModel) {
  const currentEditor = useService(EditorService).editor;
  const hostContainer = useLiveData(currentEditor.editorContainer$);
  const gfxController = hostContainer?.std.get(GfxControllerIdentifier);
  const [collapsed, setCollapsed] = useState(() =>
    resolveNoteCollapseState(noteBlock.props.edgeless),
  );

  useEffect(() => {
    return noteBlock.props.edgeless$.subscribe((nextState) => {
      setCollapsed(resolveNoteCollapseState(nextState));
    });
  }, [noteBlock.props.edgeless$]);

  useEffect(() => {
    if (!gfxController) return;
    const subscription = gfxController.selection.slots.updated.subscribe(() => {
      const sel = gfxController.selection;
      const shouldUnfold =
        !noteBlock.store.readonly &&
        Boolean(noteBlock.props.edgeless.collapse) &&
        sel.editing &&
        sel.has(noteBlock.id);
      if (shouldUnfold) {
        applyNoteCollapseState(noteBlock, false);
      }
    });
    return () => subscription.unsubscribe();
  }, [gfxController, noteBlock]);

  const toggleFold = useCallback(() => {
    if (noteBlock.store.readonly) return;
    const nextCollapsed = !collapsed;
    const headerTelemetry = track.edgeless.pageBlock.headerToolbar;
    headerTelemetry.toggle({ type: nextCollapsed ? "collapse" : "expand" });
    applyNoteCollapseState(noteBlock, nextCollapsed, () => {
      gfxController?.selection.clear();
    });
  }, [collapsed, gfxController, noteBlock]);

  return { collapsed, toggleFold };
}

/** Floating header toolbar for page-mode notes and solo Mermaid diagram notes. */
export function EdgelessNoteHeader({
  note,
  std,
}: {
  note: NoteBlockModel;
  std: BlockStdScope;
}) {
  const t = useI18n();
  const currentEditor = useService(EditorService).editor;
  const pageTitle = useLiveData(useService(DocService).doc.title$);
  const insidePeekView = useInsidePeekView();
  const { collapsed, toggleFold } = useCanvasNoteFold(note);
  const { diagram, diagramTitle } = useTrackedMermaidTitle(note);

  const splitTitle = useMemo(() => extractEmojiIcon(pageTitle), [pageTitle]);
  const titleHint = mermaidMessages.titlePlaceholder();
  const headerTelemetry = track.edgeless.pageBlock.headerToolbar;

  const handleOpenPage = useCallback(() => {
    headerTelemetry.switchPageMode();
    currentEditor.setMode("page");
  }, [currentEditor, headerTelemetry]);

  const handleInfoTrack = useCallback(() => {
    headerTelemetry.openDocInfo();
  }, [headerTelemetry]);

  const handleLinkTrack = useCallback(() => {
    headerTelemetry.copyBlockToLink();
  }, [headerTelemetry]);

  const commitDiagramTitle = useCallback(
    (nextTitle: string) => {
      const diagramView = diagram
        ? (std.view.getBlock(diagram.id) as MermaidBlockComponent | null)
        : null;
      diagramView?.editDiagramTitle(nextTitle);
    },
    [diagram, std.view],
  );

  const titleContent = diagram ? (
    <InlineEdit
      editable={!note.store.readonly}
      value={diagramTitle}
      placeholder={titleHint}
      inputAttrs={{ "aria-label": titleHint }}
      onChange={commitDiagramTitle}
    />
  ) : collapsed ? (
    <>
      {splitTitle.emoji ? <span>{splitTitle.emoji}</span> : null}
      <CanvasOverlayTitleText emphasis="strong">
        {splitTitle.rest}
      </CanvasOverlayTitleText>
    </>
  ) : null;

  const titleSlot = (
    <CanvasOverlayTitleSlot data-testid="edgeless-note-title">
      {titleContent}
    </CanvasOverlayTitleSlot>
  );

  const openInPageAction = (
    <IconButton
      tooltip={t["com.myoxus.editor.edgeless-note-header.open-in-page"]()}
      data-testid="edgeless-note-view-in-page-button"
      onClick={handleOpenPage}
    >
      <ExpandFullIcon />
    </IconButton>
  );

  return (
    <CanvasBlockHeaderBar
      barTestId="edgeless-page-block-header"
      collapsed={collapsed}
      collapseDisabled={note.store.readonly}
      collapseTooltip={t[
        "com.myoxus.editor.edgeless-note-header.fold-page-block"
      ]()}
      collapseTestId="edgeless-note-toggle-button"
      onToggleCollapse={toggleFold}
      titleSlot={titleSlot}
      middleActions={openInPageAction}
      docId={note.store.id}
      showInfoButton={!insidePeekView}
      infoTestId="edgeless-note-info-button"
      onInfoTrack={handleInfoTrack}
      linkBlockId={note.id}
      linkMode="edgeless"
      linkTestId="edgeless-note-link-button"
      onLinkTrack={handleLinkTrack}
    />
  );
}

/** Floating header toolbar for embedded synced-doc blocks on the canvas. */
export function EdgelessEmbedSyncedDocHeader({
  model,
  std,
}: {
  model: EmbedSyncedDocModel;
  std: BlockStdScope;
}) {
  const t = useI18n();
  const workbench = useService(WorkbenchService).workbench;
  const metaService = useService(DocDisplayMetaService);
  const targetPageId = model.props.pageId;
  const docTitle = useLiveData(
    metaService.title$(targetPageId, {
      title: model.props.title,
      reference: true,
    }),
  );
  const [folded, setFolded] = useState(() => model.isFolded);

  useEffect(() => {
    return model.props.preFoldHeight$.subscribe((preHeight) => {
      setFolded(Boolean(preHeight));
    });
  }, [model.props.preFoldHeight$]);

  const toggleFold = useCallback(() => {
    applySyncedDocFoldState(model);
  }, [model]);

  const openDirect = useCallback(() => {
    workbench.openDoc({ docId: targetPageId });
  }, [targetPageId, workbench]);

  const openMenuEntries = useMemo(() => {
    const openInCenterPeek = () => {
      const blockView = std.view.getBlock(model.id);
      if (
        blockView instanceof EmbedSyncedDocBlockComponent &&
        isPeekable(blockView)
      ) {
        peek(blockView);
      }
    };

    const candidates = [
      {
        id: "open-in-active-view",
        label: t["com.myoxus.peek-view-controls.open-doc"](),
        icon: <ExpandFullIcon />,
        enabled: true,
        trigger: () => workbench.openDoc(targetPageId),
      },
      {
        id: "open-in-center-peek",
        label: t["com.myoxus.peek-view-controls.open-doc-in-center-peek"](),
        icon: <CenterPeekIcon />,
        enabled: true,
        trigger: openInCenterPeek,
      },
      {
        id: "open-in-split-view",
        label: t["com.myoxus.peek-view-controls.open-doc-in-split-view"](),
        icon: <SplitViewIcon />,
        enabled: BUILD_CONFIG.isElectron,
        trigger: () => workbench.openDoc(targetPageId, { at: "beside" }),
      },
      {
        id: "open-in-new-tab",
        label: t["com.myoxus.peek-view-controls.open-doc-in-new-tab"](),
        icon: <OpenInNewIcon />,
        enabled: true,
        trigger: () => workbench.openDoc(targetPageId, { at: "new-tab" }),
      },
    ];
    return candidates.filter((entry) => entry.enabled);
  }, [model.id, std.view, t, targetPageId, workbench]);

  const isCollapsed = Boolean(model.props.preFoldHeight);

  const titleSlot = (
    <CanvasOverlayTitleSlot
      data-collapsed={isCollapsed}
      data-testid="edgeless-embed-synced-doc-title"
    >
      <CanvasOverlayTitleIcon>
        <LinkedPageIcon />
      </CanvasOverlayTitleIcon>
      <CanvasOverlayTitleText emphasis={isCollapsed ? "balanced" : "default"}>
        {docTitle}
      </CanvasOverlayTitleText>
    </CanvasOverlayTitleSlot>
  );

  const openControls = (
    <div>
      <Button variant="plain" onClick={openDirect} prefix={<ExpandFullIcon />}>
        {t["com.myoxus.editor.edgeless-embed-synced-doc-header.open"]()}
      </Button>
      <Menu
        contentOptions={{ align: "center" }}
        items={openMenuEntries.map((entry) => (
          <MenuItem
            key={entry.id}
            type="default"
            prefixIcon={entry.icon}
            onClick={entry.trigger}
          >
            {entry.label}
          </MenuItem>
        ))}
      >
        <IconButton
          icon={<ArrowDownSmallIcon />}
          onDoubleClickCapture={stopPropagation}
        />
      </Menu>
    </div>
  );

  return (
    <CanvasBlockHeaderBar
      stopPointerDown
      collapsed={folded}
      foldDataAttr={folded}
      collapseTooltip={
        folded
          ? t["com.myoxus.editor.edgeless-embed-synced-doc-header.unfold"]()
          : t["com.myoxus.editor.edgeless-embed-synced-doc-header.fold"]()
      }
      collapseTestId="edgeless-embed-synced-doc-fold-button"
      onToggleCollapse={toggleFold}
      titleSlot={titleSlot}
      middleActions={openControls}
      docId={targetPageId}
      infoTestId="edgeless-embed-synced-doc-info-button"
      linkTestId="edgeless-embed-synced-doc-copy-link-button"
    />
  );
}
