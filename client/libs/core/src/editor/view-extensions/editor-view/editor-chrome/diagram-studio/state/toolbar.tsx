// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowRightBigIcon,
  CheckIcon,
  ChevronDownIcon,
  CircleIcon,
  DeleteIcon,
  DiamondIcon,
  EditIcon,
  GitBranchIcon,
  GroupIcon,
  LayoutIcon,
  MessageSquareTextIcon,
  MinusIcon,
  PlayIcon,
  PlusIcon,
  RoundedRectangleIcon,
  StopIcon,
  WorkflowIcon,
} from "@myoxus/icons/react";
import { useLiveData } from "@myoxus/infra";
import {
  Button,
  Divider,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MyoxusText,
  MyoxusTextInput,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
} from "@myoxus/ui-facade";
import type {
  MermaidStateDirection,
  NamedStateNotation,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import {
  blurTarget,
  DiagramStudioGalleryGrid,
  DiagramStudioShell,
  keepEditorFocus,
} from "../shell";
import { StateStudioController } from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

const STATE_DIRECTIONS: readonly MermaidStateDirection[] = [
  "TB",
  "LR",
  "BT",
  "RL",
];

export interface StateStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

export function StateStudioToolbar({
  editor,
  doc,
  readonly = false,
}: StateStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(() => new StateStudioController(editor), [editor]);
  useEffect(() => () => controller.dispose(), [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  const [statesOpen, setStatesOpen] = useState(false);
  const [controlOpen, setControlOpen] = useState(false);
  const [transOpen, setTransOpen] = useState(false);
  const [descOpen, setDescOpen] = useState(false);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [labelOpen, setLabelOpen] = useState(false);
  const [labelDraft, setLabelDraft] = useState("");
  const [descDraft, setDescDraft] = useState("");
  const [transFrom, setTransFrom] = useState("[*]");
  const [transTo, setTransTo] = useState("");
  const [transLabel, setTransLabel] = useState("");

  const closePopovers = useCallback(() => {
    setStatesOpen(false);
    setControlOpen(false);
    setTransOpen(false);
    setDescOpen(false);
    setSourceOpen(false);
    setLabelOpen(false);
  }, []);

  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const selectionIdentity =
    state.selectedState?.sourceKey ??
    state.selectedComposite?.sourceKey ??
    state.selectedTransition?.id ??
    state.selectedNote?.id ??
    state.selectionKind;

  useEffect(() => {
    setLabelOpen(false);
    setDescOpen(false);
  }, [selectionIdentity]);

  const canConnectTwo = !effectiveReadonly && state.quickConnectPair !== null;
  const canOpenTransition = !effectiveReadonly && state.states.length >= 1;

  const fromOptions = useMemo(
    () => [
      {
        id: "[*]",
        label: `[*] ${t["com.myoxus.editor.mermaid.state-start"]()}`,
      },
      ...state.states.map((s) => ({ id: s.id, label: s.label })),
    ],
    [state.states, t],
  );

  const toOptions = useMemo(
    () => [
      ...state.states.map((s) => ({ id: s.id, label: s.label })),
      { id: "[*]", label: `[*] ${t["com.myoxus.editor.mermaid.state-end"]()}` },
    ],
    [state.states, t],
  );

  const stateGalleryItems = useMemo(
    () => [
      {
        id: "state",
        label: t["com.myoxus.editor.mermaid.state-node"](),
        icon: <RoundedRectangleIcon />,
      },
      {
        id: "composite",
        label: t["com.myoxus.editor.mermaid.state-composite"](),
        icon: <GroupIcon />,
      },
      {
        id: "note",
        label: t["com.myoxus.editor.mermaid.sequence-note"](),
        icon: <MessageSquareTextIcon />,
      },
    ],
    [t],
  );

  const controlGalleryItems = useMemo(
    () => [
      {
        id: "start",
        label: `${t["com.myoxus.editor.mermaid.state-start"]()} ([*])`,
        icon: <PlayIcon />,
        disabled: state.states.length === 0,
      },
      {
        id: "end",
        label: `${t["com.myoxus.editor.mermaid.state-end"]()} ([*])`,
        icon: <StopIcon />,
        disabled: state.states.length === 0,
      },
      {
        id: "choice",
        label: t["com.myoxus.editor.mermaid.state-choice"](),
        icon: <DiamondIcon />,
      },
      {
        id: "fork",
        label: t["com.myoxus.editor.mermaid.state-fork"](),
        icon: <GitBranchIcon />,
      },
      {
        id: "join",
        label: t["com.myoxus.editor.mermaid.state-join"](),
        icon: <MinusIcon />,
      },
    ],
    [state.states.length, t],
  );

  const stateKindOptions: ReadonlyArray<{
    readonly kind: NamedStateNotation | "state";
    readonly label: string;
  }> = useMemo(
    () => [
      { kind: "state", label: t["com.myoxus.editor.mermaid.state-node"]() },
      { kind: "choice", label: t["com.myoxus.editor.mermaid.state-choice"]() },
      { kind: "fork", label: t["com.myoxus.editor.mermaid.state-fork"]() },
      { kind: "join", label: t["com.myoxus.editor.mermaid.state-join"]() },
    ],
    [t],
  );

  const openTransitionBuilder = () => {
    const first =
      (state.selectedState &&
      state.selectedState.kind !== "start" &&
      state.selectedState.kind !== "end"
        ? state.selectedState.id
        : state.selectedComposite?.id) ??
      state.states[0]?.id ??
      "[*]";
    const second =
      state.states.find((s) => s.id !== first)?.id ??
      (first === "[*]" ? (state.states[0]?.id ?? "[*]") : "[*]");
    setTransFrom(first);
    setTransTo(second);
    setTransLabel("");
    setTransOpen(true);
  };

  const primaryTools = (
    <>
      <Popover
        opened={statesOpen}
        onChange={setStatesOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={statesOpen ? "secondary" : "plain"}
            size="default"
            prefix={<RoundedRectangleIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="state-ribbon-states"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !statesOpen;
              closePopovers();
              setStatesOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.state.states"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.state.states"]()}
            items={stateGalleryItems}
            testIdPrefix="state-insert-state"
            onPick={(id) => {
              if (id === "state") controller.addState();
              else if (id === "composite") controller.addComposite();
              else if (id === "note") controller.addNote();
              setStatesOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Popover
        opened={controlOpen}
        onChange={setControlOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={controlOpen ? "secondary" : "plain"}
            size="default"
            prefix={<CircleIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="state-ribbon-control"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !controlOpen;
              closePopovers();
              setControlOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.state.control"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.state.control"]()}
            items={controlGalleryItems}
            testIdPrefix="state-insert-control"
            onPick={(id) => {
              if (id === "start" || id === "end") {
                controller.addTerminal(id);
              } else if (id === "choice" || id === "fork" || id === "join") {
                controller.addPseudostate(id);
              }
              setControlOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Divider orientation="vertical" />

      {canConnectTwo ? (
        <Button
          variant="secondary"
          size="default"
          prefix={<ArrowRightBigIcon />}
          data-testid="state-ribbon-transition"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            if (!state.quickConnectPair) return;
            controller.addTransition({
              from: state.quickConnectPair[0],
              to: state.quickConnectPair[1],
            });
          }}
        >
          {t["com.myoxus.diagram.studio.state.transition"]()}
        </Button>
      ) : (
        <Popover
          opened={transOpen}
          onChange={setTransOpen}
          position="bottom-start"
          fitViewport
        >
          <PopoverTarget>
            <Button
              variant={transOpen ? "secondary" : "plain"}
              size="default"
              prefix={<ArrowRightBigIcon />}
              suffix={<ChevronDownIcon />}
              disabled={!canOpenTransition}
              data-testid="state-ribbon-transition"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                const next = !transOpen;
                closePopovers();
                if (next) openTransitionBuilder();
              }}
            >
              {t["com.myoxus.diagram.studio.state.transition"]()}
            </Button>
          </PopoverTarget>
          <PopoverContent>
            <Stack
              gap="xs"
              w={DIAGRAM_POPOVER_WIDTH.standard}
              data-testid="state-transition-popover"
            >
              <MyoxusText tone="secondary" typographySlot="caption">
                {t["com.myoxus.diagram.studio.state.transition"]()}
              </MyoxusText>
              <Group gap="xs" wrap="nowrap">
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={fromOptions.map((opt) => (
                    <MenuItem
                      key={`from-${opt.id}`}
                      suffixIcon={
                        transFrom === opt.id ? <CheckIcon /> : undefined
                      }
                      onClick={() => setTransFrom(opt.id)}
                    >
                      {opt.label}
                    </MenuItem>
                  ))}
                >
                  <Button
                    variant="secondary"
                    size="small"
                    suffix={<ChevronDownIcon />}
                    data-testid="state-trans-from"
                  >
                    <MyoxusText
                      component="span"
                      truncate
                      maw={DIAGRAM_LABEL_MAW.sm}
                    >
                      {fromOptions.find((o) => o.id === transFrom)?.label ??
                        transFrom}
                    </MyoxusText>
                  </Button>
                </Menu>
                <ArrowRightBigIcon />
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={toOptions.map((opt) => (
                    <MenuItem
                      key={`to-${opt.id}`}
                      suffixIcon={
                        transTo === opt.id ? <CheckIcon /> : undefined
                      }
                      onClick={() => setTransTo(opt.id)}
                    >
                      {opt.label}
                    </MenuItem>
                  ))}
                >
                  <Button
                    variant="secondary"
                    size="small"
                    suffix={<ChevronDownIcon />}
                    data-testid="state-trans-to"
                  >
                    <MyoxusText
                      component="span"
                      truncate
                      maw={DIAGRAM_LABEL_MAW.sm}
                    >
                      {toOptions.find((o) => o.id === transTo)?.label ??
                        transTo}
                    </MyoxusText>
                  </Button>
                </Menu>
              </Group>
              <Group gap="xs" wrap="nowrap">
                <MyoxusTextInput
                  value={transLabel}
                  onChange={setTransLabel}
                  placeholder={t["com.myoxus.flowchart.toolbar.edge-label"]()}
                  data-testid="state-trans-label-input"
                  onKeyDown={(event) => {
                    if (
                      event.key === "Enter" &&
                      transFrom &&
                      transTo &&
                      !(transFrom === "[*]" && transTo === "[*]")
                    ) {
                      controller.addTransition({
                        from: transFrom,
                        to: transTo,
                        label: transLabel,
                      });
                      setTransOpen(false);
                    }
                  }}
                />
                <Button
                  variant="primary"
                  size="small"
                  disabled={
                    !transFrom ||
                    !transTo ||
                    (transFrom === "[*]" && transTo === "[*]")
                  }
                  data-testid="state-trans-add-confirm"
                  onClick={() => {
                    controller.addTransition({
                      from: transFrom,
                      to: transTo,
                      label: transLabel,
                    });
                    setTransOpen(false);
                  }}
                >
                  {t["com.myoxus.editor.mermaid.architecture-add"]()}
                </Button>
              </Group>
            </Stack>
          </PopoverContent>
        </Popover>
      )}

      <Divider orientation="vertical" />

      <Menu
        contentOptions={{ align: "start" }}
        items={STATE_DIRECTIONS.map((dir) => (
          <MenuItem
            key={dir}
            suffixIcon={state.direction === dir ? <CheckIcon /> : undefined}
            data-testid={`state-direction-${dir}`}
            onClick={() => controller.setDirection(dir)}
          >
            {dir}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="default"
          prefix={<WorkflowIcon />}
          suffix={<ChevronDownIcon />}
          disabled={state.nodeCount === 0}
          data-testid="state-ribbon-direction"
          onMouseDown={keepEditorFocus}
        >
          {state.direction}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="default"
        disabled={state.nodeCount === 0}
        aria-label={t["com.myoxus.editor.mermaid.class-apply-layout"]()}
        tooltip={t["com.myoxus.editor.mermaid.class-apply-layout"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="state-ribbon-auto-layout"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.applyAutoLayout();
        }}
      >
        <LayoutIcon />
      </IconButton>
    </>
  );

  const renderLabelPopover = (
    currentLabel: string,
    onApply: (next: string) => void,
    placeholder: string,
  ) => (
    <Popover
      opened={labelOpen}
      onChange={setLabelOpen}
      position="bottom-start"
      fitViewport
    >
      <PopoverTarget>
        <Button
          variant={labelOpen ? "secondary" : "plain"}
          size="small"
          prefix={<EditIcon />}
          data-testid="state-ribbon-edit-label"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            const next = !labelOpen;
            closePopovers();
            setLabelDraft(currentLabel);
            setLabelOpen(next);
          }}
        >
          <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
            {currentLabel || placeholder}
          </MyoxusText>
        </Button>
      </PopoverTarget>
      <PopoverContent>
        <Group gap="xs" w={DIAGRAM_POPOVER_WIDTH.compact} wrap="nowrap">
          <MyoxusTextInput
            value={labelDraft}
            onChange={setLabelDraft}
            placeholder={placeholder}
            data-testid="state-label-input"
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                onApply(labelDraft);
                setLabelOpen(false);
              }
            }}
          />
          <Button
            variant="primary"
            size="small"
            data-testid="state-label-apply"
            onClick={() => {
              onApply(labelDraft);
              setLabelOpen(false);
            }}
          >
            {t["com.myoxus.editor.mermaid.architecture-apply"]()}
          </Button>
        </Group>
      </PopoverContent>
    </Popover>
  );

  const secondaryTools = state.selectedState ? (
    <>
      {state.selectedState.kind !== "start" &&
        state.selectedState.kind !== "end" && (
          <>
            {state.selectedState.kind === "state" &&
              renderLabelPopover(
                state.selectedState.label,
                (next) => controller.editSelectedStateLabel(next),
                t["com.myoxus.editor.mermaid.state-node"](),
              )}
            <Menu
              contentOptions={{ align: "start" }}
              items={stateKindOptions.map((opt) => (
                <MenuItem
                  key={opt.kind}
                  suffixIcon={
                    state.selectedState?.kind === opt.kind ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  data-testid={`state-kind-${opt.kind}`}
                  onClick={() => controller.convertSelectedStateKind(opt.kind)}
                >
                  {opt.label}
                </MenuItem>
              ))}
            >
              <Button
                variant="plain"
                size="small"
                suffix={<ChevronDownIcon />}
                data-testid="state-ribbon-kind"
                onMouseDown={keepEditorFocus}
              >
                {stateKindOptions.find(
                  (o) => o.kind === state.selectedState?.kind,
                )?.label ?? state.selectedState.kind}
              </Button>
            </Menu>

            {state.selectedState.kind === "state" && (
              <>
                <Popover
                  opened={descOpen}
                  onChange={setDescOpen}
                  position="bottom-start"
                  fitViewport
                >
                  <PopoverTarget>
                    <Button
                      variant={descOpen ? "secondary" : "plain"}
                      size="small"
                      prefix={<PlusIcon />}
                      data-testid="state-ribbon-descriptions"
                      onMouseDown={keepEditorFocus}
                      onClick={(event) => {
                        blurTarget(event);
                        const next = !descOpen;
                        closePopovers();
                        setDescDraft("");
                        setDescOpen(next);
                      }}
                    >
                      {t["com.myoxus.common.description"]()}
                    </Button>
                  </PopoverTarget>
                  <PopoverContent>
                    <Stack
                      gap="xs"
                      w={DIAGRAM_POPOVER_WIDTH.smPlus}
                      data-testid="state-desc-popover"
                    >
                      <MyoxusText tone="secondary" typographySlot="caption">
                        {t["com.myoxus.common.description"]()}
                      </MyoxusText>
                      {state.selectedState.descriptions.map((desc) => (
                        <Group
                          key={desc.id}
                          justify="space-between"
                          gap="xs"
                          wrap="nowrap"
                        >
                          <MyoxusText truncate fallbackSlot="body-small">
                            {desc.text}
                          </MyoxusText>
                          <IconButton
                            variant="plain"
                            size="small"
                            aria-label={t["Delete"]()}
                            onClick={() =>
                              controller.deleteDescription(desc.id)
                            }
                          >
                            <DeleteIcon />
                          </IconButton>
                        </Group>
                      ))}
                      <Group gap="xs" wrap="nowrap">
                        <MyoxusTextInput
                          value={descDraft}
                          onChange={setDescDraft}
                          placeholder="entry / validate()"
                          data-testid="state-desc-input"
                          onKeyDown={(event) => {
                            if (event.key === "Enter" && descDraft.trim()) {
                              controller.addDescriptionToSelectedState(
                                descDraft,
                              );
                              setDescDraft("");
                            }
                          }}
                        />
                        <Button
                          variant="primary"
                          size="small"
                          disabled={!descDraft.trim()}
                          data-testid="state-desc-add-confirm"
                          onClick={() => {
                            controller.addDescriptionToSelectedState(descDraft);
                            setDescDraft("");
                          }}
                        >
                          {t["com.myoxus.editor.mermaid.architecture-add"]()}
                        </Button>
                      </Group>
                    </Stack>
                  </PopoverContent>
                </Popover>

                <Divider orientation="vertical" />

                <Button
                  variant="plain"
                  size="small"
                  prefix={<PlayIcon />}
                  data-testid="state-ribbon-quick-start"
                  onMouseDown={keepEditorFocus}
                  onClick={(event) => {
                    blurTarget(event);
                    controller.addTerminal("start");
                  }}
                >
                  {t["com.myoxus.editor.mermaid.state-start"]()}
                </Button>
                <Button
                  variant="plain"
                  size="small"
                  prefix={<StopIcon />}
                  data-testid="state-ribbon-quick-end"
                  onMouseDown={keepEditorFocus}
                  onClick={(event) => {
                    blurTarget(event);
                    controller.addTerminal("end");
                  }}
                >
                  {t["com.myoxus.editor.mermaid.state-end"]()}
                </Button>
              </>
            )}
          </>
        )}

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="state-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedComposite ? (
    <>
      {renderLabelPopover(
        state.selectedComposite.label,
        (next) => controller.editSelectedCompositeLabel(next),
        t["com.myoxus.editor.mermaid.state-composite"](),
      )}
      <Button
        variant="plain"
        size="small"
        prefix={<PlusIcon />}
        data-testid="state-ribbon-add-region"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.addRegionToSelectedComposite();
        }}
      >
        {t["com.myoxus.editor.mermaid.state-add-region"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="state-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedTransition ? (
    <>
      {renderLabelPopover(
        state.selectedTransition.label,
        (next) => controller.editSelectedTransitionLabel(next),
        t["com.myoxus.flowchart.toolbar.edge-label"](),
      )}
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="state-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedNote ? (
    <>
      {renderLabelPopover(
        state.selectedNote.label,
        (next) => controller.editSelectedNoteText(next),
        t["com.myoxus.editor.mermaid.sequence-note"](),
      )}
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="state-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : (
    <>
      <Button
        variant="plain"
        size="small"
        disabled
        prefix={<RoundedRectangleIcon />}
      >
        {t["com.myoxus.editor.mermaid.state-node"]()}
      </Button>
      <Button
        variant="plain"
        size="small"
        disabled
        prefix={<ArrowRightBigIcon />}
      >
        {t["com.myoxus.diagram.studio.state.transition"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectionKind === "none"}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="state-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  );

  return (
    <DiagramStudioShell
      ariaLabel={t["com.myoxus.diagram.studio.state.label"]()}
      toolbarTestId="state-studio-toolbar"
      testIdPrefix="state"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="stateDiagram-v2"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "state-diagram")}
      onExportSvg={() => void controller.exportSvg(docTitle || "state-diagram")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={state.nodeCount === 0}
      blankHint={t["com.myoxus.diagram.studio.state.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
