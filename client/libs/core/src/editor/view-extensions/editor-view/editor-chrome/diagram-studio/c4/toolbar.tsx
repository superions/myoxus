// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftRightIcon,
  ArrowRightBigIcon,
  CheckIcon,
  ChevronDownIcon,
  CubePanelIcon,
  CylinderIcon,
  DeleteIcon,
  EditIcon,
  GroupIcon,
  LayersIcon,
  LayoutIcon,
  LineStyleIcon,
  ServerIcon,
  ShieldIcon,
  SquareIcon,
  UserIcon,
  UsersIcon,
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
import {
  C4_HEADERS,
  type MermaidC4BoundaryKind,
  type MermaidC4ElementKind,
  type MermaidC4Header,
  type MermaidC4RelationshipKind,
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
import {
  c4BoundarySupportsType,
  c4ElementSupportsTechnology,
  C4StudioController,
} from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

const C4_PEOPLE_SYSTEMS: readonly MermaidC4ElementKind[] = [
  "Person",
  "Person_Ext",
  "System",
  "System_Ext",
  "SystemDb",
  "SystemDb_Ext",
  "SystemQueue",
  "SystemQueue_Ext",
];

const C4_CONTAINERS_COMPONENTS: readonly MermaidC4ElementKind[] = [
  "Container",
  "Container_Ext",
  "ContainerDb",
  "ContainerDb_Ext",
  "ContainerQueue",
  "ContainerQueue_Ext",
  "Component",
  "Component_Ext",
  "ComponentDb",
  "ComponentDb_Ext",
  "ComponentQueue",
  "ComponentQueue_Ext",
];

const C4_BOUNDARY_KINDS_UI: readonly MermaidC4BoundaryKind[] = [
  "System_Boundary",
  "Container_Boundary",
  "Enterprise_Boundary",
  "Boundary",
  "Deployment_Node",
  "Node",
];

const C4_REL_KINDS_UI: ReadonlyArray<{
  readonly kind: MermaidC4RelationshipKind;
  readonly label: string;
}> = [
  { kind: "Rel", label: "Rel (Standard)" },
  { kind: "BiRel", label: "BiRel (Bidirectional)" },
  { kind: "Rel_D", label: "Rel_D (Down)" },
  { kind: "Rel_U", label: "Rel_U (Up)" },
  { kind: "Rel_R", label: "Rel_R (Right)" },
  { kind: "Rel_L", label: "Rel_L (Left)" },
  { kind: "Rel_Back", label: "Rel_Back (Reverse)" },
];

function c4ElementIcon(kind: string) {
  if (kind.startsWith("Person")) return <UserIcon />;
  if (kind.includes("Db")) return <CylinderIcon />;
  if (kind.includes("Queue")) return <ArrowRightBigIcon />;
  if (kind.startsWith("Container")) return <CubePanelIcon />;
  if (kind.startsWith("Component")) return <LayersIcon />;
  return <ServerIcon />;
}

function c4KindLabel(kind: string): string {
  return kind
    .replace(/_Ext$/, " (Ext)")
    .replace(/_Boundary$/, " Boundary")
    .replace(/_/g, " ");
}

export interface C4StudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

export function C4StudioToolbar({
  editor,
  doc,
  readonly = false,
}: C4StudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(() => new C4StudioController(editor), [editor]);
  useEffect(() => () => controller.dispose(), [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  const [peopleOpen, setPeopleOpen] = useState(false);
  const [containersOpen, setContainersOpen] = useState(false);
  const [boundariesOpen, setBoundariesOpen] = useState(false);
  const [relOpen, setRelOpen] = useState(false);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [editOpen, setEditOpen] = useState(false);
  const [labelDraft, setLabelDraft] = useState("");
  const [techDraft, setTechDraft] = useState("");
  const [descDraft, setDescDraft] = useState("");
  const [relFromAlias, setRelFromAlias] = useState("");
  const [relTargetAlias, setRelTargetAlias] = useState("");
  const [relKind, setRelKind] = useState<MermaidC4RelationshipKind>("Rel");
  const [relLabel, setRelLabel] = useState("Uses");

  const closePopovers = useCallback(() => {
    setPeopleOpen(false);
    setContainersOpen(false);
    setBoundariesOpen(false);
    setRelOpen(false);
    setSourceOpen(false);
    setEditOpen(false);
  }, []);

  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const selectionIdentity =
    state.selectedElement?.selectionId ??
    state.selectedBoundary?.selectionId ??
    state.selectedRelationship?.selectionId ??
    state.selectionKind;

  useEffect(() => {
    setEditOpen(false);
  }, [selectionIdentity]);

  const selectedSourceElement = useMemo(() => {
    const id = state.selectedElementIds[0];
    if (!id) return null;
    return state.elements.find((e) => e.selectionId === id) ?? null;
  }, [state.elements, state.selectedElementIds]);

  const relTargets = useMemo(
    () => state.elements.filter((e) => e.alias !== relFromAlias),
    [relFromAlias, state.elements],
  );

  const canConnectTwo =
    !effectiveReadonly && state.selectedElementIds.length === 2;
  const canConnectPopover = !effectiveReadonly && state.elements.length >= 2;

  const peopleGalleryItems = useMemo(
    () =>
      C4_PEOPLE_SYSTEMS.map((kind) => ({
        id: kind,
        label: c4KindLabel(kind),
        icon: c4ElementIcon(kind),
      })),
    [],
  );

  const containerGalleryItems = useMemo(
    () =>
      C4_CONTAINERS_COMPONENTS.map((kind) => ({
        id: kind,
        label: c4KindLabel(kind),
        icon: c4ElementIcon(kind),
      })),
    [],
  );

  const boundaryGalleryItems = useMemo(
    () =>
      C4_BOUNDARY_KINDS_UI.map((kind) => ({
        id: kind,
        label: c4KindLabel(kind),
        icon: kind.includes("Node") ? <ServerIcon /> : <GroupIcon />,
      })),
    [],
  );

  const primaryTools = (
    <>
      <Menu
        contentOptions={{ align: "start" }}
        items={C4_HEADERS.map((header) => (
          <MenuItem
            key={header}
            suffixIcon={state.header === header ? <CheckIcon /> : undefined}
            data-testid={`c4-header-${header}`}
            onClick={() => controller.setHeader(header as MermaidC4Header)}
          >
            {header}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="default"
          prefix={<ShieldIcon />}
          suffix={<ChevronDownIcon />}
          tooltip={t["com.myoxus.diagram.studio.c4.level"]()}
          tooltipOptions={{ side: "bottom" }}
          data-testid="c4-ribbon-level"
          onMouseDown={keepEditorFocus}
        >
          {state.header}
        </Button>
      </Menu>

      <Divider orientation="vertical" />

      <Popover
        opened={peopleOpen}
        onChange={setPeopleOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={peopleOpen ? "secondary" : "plain"}
            size="default"
            prefix={<UsersIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="c4-ribbon-people-systems"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !peopleOpen;
              closePopovers();
              setPeopleOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.c4.people-systems"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.c4.people-systems"]()}
            items={peopleGalleryItems}
            testIdPrefix="c4-insert-people"
            onPick={(kind) => {
              controller.addElement(kind as MermaidC4ElementKind);
              setPeopleOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Popover
        opened={containersOpen}
        onChange={setContainersOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={containersOpen ? "secondary" : "plain"}
            size="default"
            prefix={<CubePanelIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="c4-ribbon-containers"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !containersOpen;
              closePopovers();
              setContainersOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.c4.containers-components"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.c4.containers-components"]()}
            items={containerGalleryItems}
            testIdPrefix="c4-insert-container"
            onPick={(kind) => {
              controller.addElement(kind as MermaidC4ElementKind);
              setContainersOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Popover
        opened={boundariesOpen}
        onChange={setBoundariesOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={boundariesOpen ? "secondary" : "plain"}
            size="default"
            prefix={<GroupIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="c4-ribbon-boundaries"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !boundariesOpen;
              closePopovers();
              setBoundariesOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.c4.boundaries"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.c4.boundaries"]()}
            items={boundaryGalleryItems}
            testIdPrefix="c4-insert-boundary"
            onPick={(kind) => {
              controller.addBoundary(kind as MermaidC4BoundaryKind);
              setBoundariesOpen(false);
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
          data-testid="c4-ribbon-connect"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            const fromEl = state.elements.find(
              (e) => e.selectionId === state.selectedElementIds[0],
            );
            const toEl = state.elements.find(
              (e) => e.selectionId === state.selectedElementIds[1],
            );
            if (fromEl && toEl) {
              controller.addRelationship({
                fromAlias: fromEl.alias,
                toAlias: toEl.alias,
              });
            }
          }}
        >
          {t["com.myoxus.editor.mermaid.visual-connect"]()}
        </Button>
      ) : (
        <Popover
          opened={relOpen}
          onChange={setRelOpen}
          position="bottom-start"
          fitViewport
        >
          <PopoverTarget>
            <Button
              variant={relOpen ? "secondary" : "plain"}
              size="default"
              prefix={<ArrowRightBigIcon />}
              suffix={<ChevronDownIcon />}
              disabled={!canConnectPopover}
              data-testid="c4-ribbon-connect"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                const next = !relOpen;
                closePopovers();
                if (next && state.elements.length >= 2) {
                  const first =
                    selectedSourceElement?.alias ??
                    state.elements[0]?.alias ??
                    "";
                  const second =
                    state.elements.find((e) => e.alias !== first)?.alias ?? "";
                  setRelFromAlias(first);
                  setRelTargetAlias(second);
                  setRelKind("Rel");
                  setRelLabel("Uses");
                }
                setRelOpen(next);
              }}
            >
              {t["com.myoxus.editor.mermaid.visual-connect"]()}
            </Button>
          </PopoverTarget>
          <PopoverContent>
            <Stack
              gap="xs"
              w={DIAGRAM_POPOVER_WIDTH.standard}
              data-testid="c4-connect-popover"
            >
              <MyoxusText tone="secondary" typographySlot="caption">
                {t["com.myoxus.editor.mermaid.visual-connect"]()}
              </MyoxusText>
              <Group gap="xs" wrap="nowrap">
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={state.elements.map((el) => (
                    <MenuItem
                      key={el.alias}
                      prefixIcon={c4ElementIcon(el.kind)}
                      suffixIcon={
                        relFromAlias === el.alias ? <CheckIcon /> : undefined
                      }
                      data-testid={`c4-connect-source-${el.alias}`}
                      onClick={() => {
                        setRelFromAlias(el.alias);
                        if (relTargetAlias === el.alias) {
                          setRelTargetAlias(
                            state.elements.find((e) => e.alias !== el.alias)
                              ?.alias ?? "",
                          );
                        }
                      }}
                    >
                      {el.label}
                    </MenuItem>
                  ))}
                >
                  <Button
                    variant="secondary"
                    size="small"
                    suffix={<ChevronDownIcon />}
                    data-testid="c4-connect-from"
                  >
                    <MyoxusText
                      component="span"
                      truncate
                      maw={DIAGRAM_LABEL_MAW.sm}
                    >
                      {state.elements.find((e) => e.alias === relFromAlias)
                        ?.label ?? relFromAlias}
                    </MyoxusText>
                  </Button>
                </Menu>
                <ArrowRightBigIcon />
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={relTargets.map((target) => (
                    <MenuItem
                      key={target.alias}
                      prefixIcon={c4ElementIcon(target.kind)}
                      suffixIcon={
                        relTargetAlias === target.alias ? (
                          <CheckIcon />
                        ) : undefined
                      }
                      data-testid={`c4-connect-target-${target.alias}`}
                      onClick={() => setRelTargetAlias(target.alias)}
                    >
                      {target.label}
                    </MenuItem>
                  ))}
                >
                  <Button
                    variant="secondary"
                    size="small"
                    suffix={<ChevronDownIcon />}
                    data-testid="c4-connect-to"
                  >
                    <MyoxusText
                      component="span"
                      truncate
                      maw={DIAGRAM_LABEL_MAW.sm}
                    >
                      {relTargets.find((e) => e.alias === relTargetAlias)
                        ?.label ?? relTargetAlias}
                    </MyoxusText>
                  </Button>
                </Menu>
              </Group>
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={C4_REL_KINDS_UI.map((item) => (
                  <MenuItem
                    key={item.kind}
                    suffixIcon={
                      relKind === item.kind ? <CheckIcon /> : undefined
                    }
                    onClick={() => setRelKind(item.kind)}
                  >
                    {item.label}
                  </MenuItem>
                ))}
              >
                <Button
                  block
                  justifyContent="space-between"
                  variant="plain"
                  size="small"
                  prefix={<LineStyleIcon />}
                  suffix={<ChevronDownIcon />}
                >
                  {C4_REL_KINDS_UI.find((r) => r.kind === relKind)?.label ??
                    relKind}
                </Button>
              </Menu>
              <Group gap="xs" wrap="nowrap">
                <MyoxusTextInput
                  value={relLabel}
                  onChange={setRelLabel}
                  placeholder="Uses"
                  data-testid="c4-connect-label-input"
                  onKeyDown={(event) => {
                    if (
                      event.key === "Enter" &&
                      relFromAlias &&
                      relTargetAlias &&
                      relFromAlias !== relTargetAlias
                    ) {
                      controller.addRelationship({
                        fromAlias: relFromAlias,
                        toAlias: relTargetAlias,
                        kind: relKind,
                        label: relLabel,
                      });
                      setRelOpen(false);
                    }
                  }}
                />
                <Button
                  variant="primary"
                  size="small"
                  disabled={
                    !relFromAlias ||
                    !relTargetAlias ||
                    relFromAlias === relTargetAlias
                  }
                  data-testid="c4-connect-confirm"
                  onClick={() => {
                    if (
                      relFromAlias &&
                      relTargetAlias &&
                      relFromAlias !== relTargetAlias
                    ) {
                      controller.addRelationship({
                        fromAlias: relFromAlias,
                        toAlias: relTargetAlias,
                        kind: relKind,
                        label: relLabel,
                      });
                      setRelOpen(false);
                    }
                  }}
                >
                  {t["com.myoxus.editor.mermaid.architecture-add"]()}
                </Button>
              </Group>
            </Stack>
          </PopoverContent>
        </Popover>
      )}

      <IconButton
        variant="plain"
        size="default"
        disabled={state.nodeCount === 0 && state.subgraphCount === 0}
        aria-label={t["com.myoxus.editor.mermaid.class-apply-layout"]()}
        tooltip={t["com.myoxus.editor.mermaid.class-apply-layout"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="c4-ribbon-auto-layout"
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

  const secondaryTools = state.selectedElement ? (
    <>
      <Popover
        opened={editOpen}
        onChange={setEditOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={editOpen ? "secondary" : "plain"}
            size="small"
            prefix={<EditIcon />}
            data-testid="c4-ribbon-edit-element"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !editOpen;
              closePopovers();
              setLabelDraft(state.selectedElement?.label ?? "");
              setTechDraft(state.selectedElement?.technology ?? "");
              setDescDraft(state.selectedElement?.description ?? "");
              setEditOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {state.selectedElement.label}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          {(() => {
            const supportsTech = c4ElementSupportsTechnology(
              state.selectedElement.kind,
            );
            const submitElementEdit = () => {
              controller.editSelectedElement({
                label: labelDraft,
                ...(supportsTech ? { technology: techDraft } : {}),
                description: descDraft,
              });
              setEditOpen(false);
            };
            return (
              <Stack
                gap="xs"
                w={DIAGRAM_POPOVER_WIDTH.md}
                data-testid="c4-element-fields-popover"
              >
                <MyoxusTextInput
                  value={labelDraft}
                  onChange={setLabelDraft}
                  placeholder={state.selectedElement.alias}
                  data-testid="c4-element-label-input"
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      submitElementEdit();
                    }
                  }}
                />
                {supportsTech && (
                  <MyoxusTextInput
                    value={techDraft}
                    onChange={setTechDraft}
                    placeholder={t["com.myoxus.diagram.studio.c4.technology"]()}
                    data-testid="c4-element-tech-input"
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        submitElementEdit();
                      }
                    }}
                  />
                )}
                <MyoxusTextInput
                  value={descDraft}
                  onChange={setDescDraft}
                  placeholder={t["com.myoxus.diagram.studio.c4.description"]()}
                  data-testid="c4-element-desc-input"
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      submitElementEdit();
                    }
                  }}
                />
                <Group justify="flex-end">
                  <Button
                    variant="primary"
                    size="small"
                    data-testid="c4-element-apply"
                    onClick={submitElementEdit}
                  >
                    {t["com.myoxus.editor.mermaid.architecture-apply"]()}
                  </Button>
                </Group>
              </Stack>
            );
          })()}
        </PopoverContent>
      </Popover>

      <Menu
        contentOptions={{ align: "start" }}
        items={[...C4_PEOPLE_SYSTEMS, ...C4_CONTAINERS_COMPONENTS].map(
          (kind) => (
            <MenuItem
              key={kind}
              prefixIcon={c4ElementIcon(kind)}
              suffixIcon={
                state.selectedElement?.kind === kind ? <CheckIcon /> : undefined
              }
              onClick={() => controller.editSelectedElement({ kind })}
            >
              {c4KindLabel(kind)}
            </MenuItem>
          ),
        )}
      >
        <Button
          variant="plain"
          size="small"
          prefix={c4ElementIcon(state.selectedElement.kind)}
          suffix={<ChevronDownIcon />}
          data-testid="c4-ribbon-element-kind"
          onMouseDown={keepEditorFocus}
        >
          {c4KindLabel(state.selectedElement.kind)}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="c4-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedBoundary ? (
    <>
      <Popover
        opened={editOpen}
        onChange={setEditOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={editOpen ? "secondary" : "plain"}
            size="small"
            prefix={<EditIcon />}
            data-testid="c4-ribbon-edit-boundary"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !editOpen;
              closePopovers();
              setLabelDraft(state.selectedBoundary?.label ?? "");
              setTechDraft(state.selectedBoundary?.type ?? "");
              setEditOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {state.selectedBoundary.label}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          {(() => {
            const supportsType = c4BoundarySupportsType(
              state.selectedBoundary.kind,
            );
            const submitBoundaryEdit = () => {
              controller.editSelectedBoundary({
                label: labelDraft,
                ...(supportsType ? { type: techDraft } : {}),
              });
              setEditOpen(false);
            };
            return (
              <Stack gap="xs" w={DIAGRAM_POPOVER_WIDTH.sm}>
                <MyoxusTextInput
                  value={labelDraft}
                  onChange={setLabelDraft}
                  placeholder={state.selectedBoundary.alias}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      submitBoundaryEdit();
                    }
                  }}
                />
                {supportsType && (
                  <MyoxusTextInput
                    value={techDraft}
                    onChange={setTechDraft}
                    placeholder={t["com.myoxus.diagram.studio.c4.technology"]()}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        submitBoundaryEdit();
                      }
                    }}
                  />
                )}
                <Group justify="flex-end">
                  <Button
                    variant="primary"
                    size="small"
                    onClick={submitBoundaryEdit}
                  >
                    {t["com.myoxus.editor.mermaid.architecture-apply"]()}
                  </Button>
                </Group>
              </Stack>
            );
          })()}
        </PopoverContent>
      </Popover>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="c4-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedRelationship ? (
    <>
      <Popover
        opened={editOpen}
        onChange={setEditOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={editOpen ? "secondary" : "plain"}
            size="small"
            prefix={<EditIcon />}
            data-testid="c4-ribbon-edit-rel"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !editOpen;
              closePopovers();
              setLabelDraft(state.selectedRelationship?.label ?? "");
              setTechDraft(state.selectedRelationship?.technology ?? "");
              setEditOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {state.selectedRelationship.label || "Rel"}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          {(() => {
            const submitRelEdit = () => {
              controller.editSelectedRelationship({
                label: labelDraft,
                technology: techDraft,
              });
              setEditOpen(false);
            };
            return (
              <Stack gap="xs" w={DIAGRAM_POPOVER_WIDTH.sm}>
                <MyoxusTextInput
                  value={labelDraft}
                  onChange={setLabelDraft}
                  placeholder="Uses"
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      submitRelEdit();
                    }
                  }}
                />
                <MyoxusTextInput
                  value={techDraft}
                  onChange={setTechDraft}
                  placeholder={t["com.myoxus.diagram.studio.c4.technology"]()}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      submitRelEdit();
                    }
                  }}
                />
                <Group justify="flex-end">
                  <Button
                    variant="primary"
                    size="small"
                    onClick={submitRelEdit}
                  >
                    {t["com.myoxus.editor.mermaid.architecture-apply"]()}
                  </Button>
                </Group>
              </Stack>
            );
          })()}
        </PopoverContent>
      </Popover>

      <Menu
        contentOptions={{ align: "start" }}
        items={C4_REL_KINDS_UI.map((item) => (
          <MenuItem
            key={item.kind}
            suffixIcon={
              state.selectedRelationship?.kind === item.kind ? (
                <CheckIcon />
              ) : undefined
            }
            onClick={() =>
              controller.editSelectedRelationship({ kind: item.kind })
            }
          >
            {item.label}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={<LineStyleIcon />}
          suffix={<ChevronDownIcon />}
          data-testid="c4-ribbon-rel-kind"
          onMouseDown={keepEditorFocus}
        >
          {state.selectedRelationship.kind}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="c4-ribbon-delete"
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
      <Button variant="plain" size="small" disabled prefix={<SquareIcon />}>
        {t["com.myoxus.diagram.studio.c4.people-systems"]()}
      </Button>
      <Button
        variant="plain"
        size="small"
        disabled
        prefix={<ArrowLeftRightIcon />}
      >
        {t["com.myoxus.editor.mermaid.visual-connect"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectionKind === "none"}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="c4-ribbon-delete"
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
      ariaLabel={t["com.myoxus.diagram.studio.c4.label"]()}
      toolbarTestId="c4-studio-toolbar"
      testIdPrefix="c4"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="c4"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "C4")}
      onExportSvg={() => void controller.exportSvg(docTitle || "C4")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={
        state.selectionKind === "none" &&
        state.nodeCount === 0 &&
        state.subgraphCount === 0
      }
      blankHint={t["com.myoxus.diagram.studio.c4.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
