// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  AlignHorizontalCenterIcon,
  AlignVerticalCenterIcon,
  ArrowLeftRightIcon,
  ArrowRightBigIcon,
  CheckIcon,
  ChevronDownIcon,
  CircleIcon,
  CloudWorkspaceIcon,
  DatabaseIcon,
  DeleteIcon,
  EditIcon,
  GlobeIcon,
  GroupIcon,
  HardDriveIcon,
  LayoutIcon,
  ServerIcon,
  SquareIcon,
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
  ToolbarQuickGroup,
} from "@myoxus/ui-facade";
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
  ArchitectureStudioController,
  type ArchitecturePort,
} from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

const ARCHITECTURE_PORTS: readonly ArchitecturePort[] = ["L", "R", "T", "B"];

function architectureBuiltinIcon(icon: string) {
  switch (icon) {
    case "server":
      return <ServerIcon />;
    case "database":
      return <DatabaseIcon />;
    case "cloud":
      return <CloudWorkspaceIcon />;
    case "disk":
      return <HardDriveIcon />;
    case "internet":
      return <GlobeIcon />;
    default:
      return <SquareIcon />;
  }
}

const ARCHITECTURE_ICON_ITEMS = [
  { id: "", label: "Plain" },
  { id: "server", label: "Server" },
  { id: "database", label: "Database" },
  { id: "cloud", label: "Cloud" },
  { id: "disk", label: "Disk / Storage" },
  { id: "internet", label: "Internet" },
] as const;

export interface ArchitectureStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

export function ArchitectureStudioToolbar({
  editor,
  doc,
  readonly = false,
}: ArchitectureStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(
    () => new ArchitectureStudioController(editor),
    [editor],
  );
  useEffect(() => () => controller.dispose(), [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  const [servicesOpen, setServicesOpen] = useState(false);
  const [groupsOpen, setGroupsOpen] = useState(false);
  const [connectOpen, setConnectOpen] = useState(false);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [labelOpen, setLabelOpen] = useState(false);
  const [labelDraft, setLabelDraft] = useState("");
  const [connFrom, setConnFrom] = useState("");
  const [connTarget, setConnTarget] = useState("");
  const [connFromPort, setConnFromPort] = useState<ArchitecturePort>("R");
  const [connToPort, setConnToPort] = useState<ArchitecturePort>("L");

  const closePopovers = useCallback(() => {
    setServicesOpen(false);
    setGroupsOpen(false);
    setConnectOpen(false);
    setSourceOpen(false);
    setLabelOpen(false);
  }, []);

  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const selectionIdentity =
    state.selectedService?.id ??
    state.selectedJunction?.id ??
    state.selectedGroup?.id ??
    state.selectedEdge?.id ??
    state.selectionKind;

  useEffect(() => {
    setLabelOpen(false);
  }, [selectionIdentity]);
  const canConnectTwo =
    !effectiveReadonly && state.selectedNodeIds.length === 2;
  const canConnectPopover = !effectiveReadonly && state.nodes.length >= 2;
  const connectTargets = useMemo(
    () => state.nodes.filter((n) => n.id !== connFrom),
    [connFrom, state.nodes],
  );

  const serviceGalleryItems = useMemo(
    () =>
      ARCHITECTURE_ICON_ITEMS.map((item) => ({
        id: item.id,
        label: item.id
          ? item.label
          : t["com.myoxus.editor.mermaid.architecture-service"](),
        icon: architectureBuiltinIcon(item.id),
      })),
    [t],
  );

  const groupGalleryItems = useMemo(
    () =>
      ARCHITECTURE_ICON_ITEMS.map((item) => ({
        id: item.id,
        label: item.id
          ? `${item.label} Group`
          : t["com.myoxus.keyboardShortcuts.group"](),
        icon: item.id ? architectureBuiltinIcon(item.id) : <GroupIcon />,
      })),
    [t],
  );

  const primaryTools = (
    <>
      <Popover
        opened={servicesOpen}
        onChange={setServicesOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={servicesOpen ? "secondary" : "plain"}
            size="default"
            prefix={<ServerIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="architecture-ribbon-services"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !servicesOpen;
              closePopovers();
              setServicesOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.architecture.services"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.architecture.services"]()}
            items={serviceGalleryItems}
            testIdPrefix="architecture-insert-service"
            onPick={(icon) => {
              controller.addService(icon);
              setServicesOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Button
        variant="plain"
        size="default"
        prefix={<CircleIcon />}
        tooltip={t["com.myoxus.editor.mermaid.architecture-add-junction"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-junction"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.addJunction();
        }}
      >
        {t["com.myoxus.editor.mermaid.architecture-junction"]()}
      </Button>

      <Popover
        opened={groupsOpen}
        onChange={setGroupsOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={groupsOpen ? "secondary" : "plain"}
            size="default"
            prefix={<GroupIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="architecture-ribbon-groups"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !groupsOpen;
              closePopovers();
              setGroupsOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.architecture.groups"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.architecture.groups"]()}
            items={groupGalleryItems}
            testIdPrefix="architecture-insert-group"
            onPick={(icon) => {
              controller.addGroup(icon);
              setGroupsOpen(false);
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
          data-testid="architecture-ribbon-connect"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            controller.connectNodes({
              from: state.selectedNodeIds[0]!,
              to: state.selectedNodeIds[1]!,
            });
          }}
        >
          {t["com.myoxus.editor.mermaid.visual-connect"]()}
        </Button>
      ) : (
        <Popover
          opened={connectOpen}
          onChange={setConnectOpen}
          position="bottom-start"
          fitViewport
        >
          <PopoverTarget>
            <Button
              variant={connectOpen ? "secondary" : "plain"}
              size="default"
              prefix={<ArrowRightBigIcon />}
              suffix={<ChevronDownIcon />}
              disabled={!canConnectPopover}
              data-testid="architecture-ribbon-connect"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                const next = !connectOpen;
                closePopovers();
                if (next && state.nodes.length >= 2) {
                  const first =
                    state.selectedNodeIds[0] ?? state.nodes[0]?.id ?? "";
                  const second =
                    state.nodes.find((n) => n.id !== first)?.id ?? "";
                  setConnFrom(first);
                  setConnTarget(second);
                  setConnFromPort("R");
                  setConnToPort("L");
                }
                setConnectOpen(next);
              }}
            >
              {t["com.myoxus.editor.mermaid.visual-connect"]()}
            </Button>
          </PopoverTarget>
          <PopoverContent>
            <Stack
              gap="xs"
              w={DIAGRAM_POPOVER_WIDTH.lg}
              data-testid="architecture-connect-popover"
            >
              <MyoxusText tone="secondary" typographySlot="caption">
                {t["com.myoxus.editor.mermaid.visual-connect"]()}
              </MyoxusText>
              <Group gap="xs" wrap="nowrap">
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={state.nodes.map((node) => (
                    <MenuItem
                      key={node.id}
                      prefixIcon={architectureBuiltinIcon(node.icon)}
                      suffixIcon={
                        connFrom === node.id ? <CheckIcon /> : undefined
                      }
                      data-testid={`architecture-connect-source-${node.id}`}
                      onClick={() => {
                        setConnFrom(node.id);
                        if (connTarget === node.id) {
                          setConnTarget(
                            state.nodes.find((n) => n.id !== node.id)?.id ?? "",
                          );
                        }
                      }}
                    >
                      {node.label}
                    </MenuItem>
                  ))}
                >
                  <Button
                    variant="secondary"
                    size="small"
                    suffix={<ChevronDownIcon />}
                    data-testid="architecture-connect-from"
                  >
                    <MyoxusText
                      component="span"
                      truncate
                      maw={DIAGRAM_LABEL_MAW.xs}
                    >
                      {state.nodes.find((n) => n.id === connFrom)?.label ??
                        connFrom}
                    </MyoxusText>
                  </Button>
                </Menu>
                <ArrowRightBigIcon />
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={connectTargets.map((target) => (
                    <MenuItem
                      key={target.id}
                      prefixIcon={architectureBuiltinIcon(target.icon)}
                      suffixIcon={
                        connTarget === target.id ? <CheckIcon /> : undefined
                      }
                      data-testid={`architecture-connect-target-${target.id}`}
                      onClick={() => setConnTarget(target.id)}
                    >
                      {target.label}
                    </MenuItem>
                  ))}
                >
                  <Button
                    variant="secondary"
                    size="small"
                    suffix={<ChevronDownIcon />}
                    data-testid="architecture-connect-to"
                  >
                    <MyoxusText
                      component="span"
                      truncate
                      maw={DIAGRAM_LABEL_MAW.xs}
                    >
                      {connectTargets.find((n) => n.id === connTarget)?.label ??
                        connTarget}
                    </MyoxusText>
                  </Button>
                </Menu>
              </Group>
              <Group justify="space-between" gap="xs" wrap="nowrap">
                <ToolbarQuickGroup>
                  {ARCHITECTURE_PORTS.map((port) => (
                    <Button
                      key={`from-${port}`}
                      variant={connFromPort === port ? "secondary" : "plain"}
                      size="small"
                      onClick={() => setConnFromPort(port)}
                    >
                      {port}
                    </Button>
                  ))}
                </ToolbarQuickGroup>
                <ArrowRightBigIcon />
                <ToolbarQuickGroup>
                  {ARCHITECTURE_PORTS.map((port) => (
                    <Button
                      key={`to-${port}`}
                      variant={connToPort === port ? "secondary" : "plain"}
                      size="small"
                      onClick={() => setConnToPort(port)}
                    >
                      {port}
                    </Button>
                  ))}
                </ToolbarQuickGroup>
              </Group>
              <Group justify="flex-end">
                <Button
                  variant="primary"
                  size="small"
                  disabled={!connFrom || !connTarget || connFrom === connTarget}
                  data-testid="architecture-connect-confirm"
                  onClick={() => {
                    controller.connectNodes({
                      from: connFrom,
                      to: connTarget,
                      fromPort: connFromPort,
                      toPort: connToPort,
                    });
                    setConnectOpen(false);
                  }}
                >
                  {t["com.myoxus.editor.mermaid.visual-connect"]()}
                </Button>
              </Group>
            </Stack>
          </PopoverContent>
        </Popover>
      )}

      <Divider orientation="vertical" />

      <IconButton
        variant="plain"
        size="default"
        disabled={state.selectedNodeIds.length < 2}
        aria-label={t["com.myoxus.editor.mermaid.architecture-align-row"]()}
        tooltip={t["com.myoxus.editor.mermaid.architecture-align-row"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-align-row"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.alignSelected("row");
        }}
      >
        <AlignHorizontalCenterIcon />
      </IconButton>
      <IconButton
        variant="plain"
        size="default"
        disabled={state.selectedNodeIds.length < 2}
        aria-label={t["com.myoxus.editor.mermaid.architecture-align-column"]()}
        tooltip={t["com.myoxus.editor.mermaid.architecture-align-column"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-align-col"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.alignSelected("column");
        }}
      >
        <AlignVerticalCenterIcon />
      </IconButton>
      <IconButton
        variant="plain"
        size="default"
        disabled={state.nodeCount === 0}
        aria-label={t["com.myoxus.editor.mermaid.class-apply-layout"]()}
        tooltip={t["com.myoxus.editor.mermaid.class-apply-layout"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-auto-layout"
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
          data-testid="architecture-ribbon-edit-label"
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
            data-testid="architecture-label-input"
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
            data-testid="architecture-label-apply"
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

  const secondaryTools = state.selectedService ? (
    <>
      {renderLabelPopover(
        state.selectedService.label,
        (next) => controller.updateSelectedService({ label: next }),
        t["com.myoxus.editor.mermaid.architecture-service"](),
      )}
      <Menu
        contentOptions={{ align: "start" }}
        items={ARCHITECTURE_ICON_ITEMS.map((item) => (
          <MenuItem
            key={item.id || "none"}
            prefixIcon={architectureBuiltinIcon(item.id)}
            suffixIcon={
              state.selectedService?.icon === item.id ? (
                <CheckIcon />
              ) : undefined
            }
            data-testid={`architecture-service-icon-${item.id || "none"}`}
            onClick={() => controller.updateSelectedService({ icon: item.id })}
          >
            {item.id
              ? item.label
              : t["com.myoxus.editor.mermaid.architecture-no-icon"]()}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={architectureBuiltinIcon(state.selectedService.icon)}
          suffix={<ChevronDownIcon />}
          data-testid="architecture-ribbon-service-icon"
          onMouseDown={keepEditorFocus}
        >
          {state.selectedService.icon ||
            t["com.myoxus.editor.mermaid.architecture-icon"]()}
        </Button>
      </Menu>

      {state.groups.length > 0 && (
        <Menu
          contentOptions={{ align: "start" }}
          items={
            <>
              <MenuItem
                suffixIcon={
                  !state.selectedService.groupId ? <CheckIcon /> : undefined
                }
                onClick={() =>
                  controller.updateSelectedService({ groupId: "" })
                }
              >
                {t["com.myoxus.editor.mermaid.option-default"]()}
              </MenuItem>
              {state.groups.map((g) => (
                <MenuItem
                  key={g.id}
                  suffixIcon={
                    state.selectedService?.groupId === g.id ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  onClick={() =>
                    controller.updateSelectedService({ groupId: g.id })
                  }
                >
                  {g.label}
                </MenuItem>
              ))}
            </>
          }
        >
          <Button
            variant="plain"
            size="small"
            prefix={<GroupIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="architecture-ribbon-assign-group"
            onMouseDown={keepEditorFocus}
          >
            {state.groups.find((g) => g.id === state.selectedService?.groupId)
              ?.label ?? t["com.myoxus.keyboardShortcuts.group"]()}
          </Button>
        </Menu>
      )}

      <Divider orientation="vertical" />

      <Button
        variant="plain"
        size="small"
        prefix={<CircleIcon />}
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.convertSelectedNode("junction");
        }}
      >
        {t["com.myoxus.editor.mermaid.architecture-junction"]()}
      </Button>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedJunction ? (
    <>
      {state.groups.length > 0 && (
        <Menu
          contentOptions={{ align: "start" }}
          items={
            <>
              <MenuItem
                suffixIcon={
                  !state.selectedJunction.groupId ? <CheckIcon /> : undefined
                }
                onClick={() => controller.updateSelectedJunctionGroup("")}
              >
                {t["com.myoxus.editor.mermaid.option-default"]()}
              </MenuItem>
              {state.groups.map((g) => (
                <MenuItem
                  key={g.id}
                  suffixIcon={
                    state.selectedJunction?.groupId === g.id ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  onClick={() => controller.updateSelectedJunctionGroup(g.id)}
                >
                  {g.label}
                </MenuItem>
              ))}
            </>
          }
        >
          <Button
            variant="plain"
            size="small"
            prefix={<GroupIcon />}
            suffix={<ChevronDownIcon />}
            onMouseDown={keepEditorFocus}
          >
            {t["com.myoxus.keyboardShortcuts.group"]()}
          </Button>
        </Menu>
      )}
      <Button
        variant="plain"
        size="small"
        prefix={<ServerIcon />}
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.convertSelectedNode("service");
        }}
      >
        {t["com.myoxus.editor.mermaid.architecture-service"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedGroup ? (
    <>
      {renderLabelPopover(
        state.selectedGroup.label,
        (next) => controller.updateSelectedGroup({ label: next }),
        t["com.myoxus.keyboardShortcuts.group"](),
      )}
      <Menu
        contentOptions={{ align: "start" }}
        items={ARCHITECTURE_ICON_ITEMS.map((item) => (
          <MenuItem
            key={item.id || "none"}
            prefixIcon={architectureBuiltinIcon(item.id)}
            suffixIcon={
              state.selectedGroup?.icon === item.id ? <CheckIcon /> : undefined
            }
            onClick={() => controller.updateSelectedGroup({ icon: item.id })}
          >
            {item.id
              ? item.label
              : t["com.myoxus.editor.mermaid.architecture-no-icon"]()}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={architectureBuiltinIcon(state.selectedGroup.icon)}
          suffix={<ChevronDownIcon />}
          onMouseDown={keepEditorFocus}
        >
          {state.selectedGroup.icon ||
            t["com.myoxus.editor.mermaid.architecture-icon"]()}
        </Button>
      </Menu>
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedEdge ? (
    <>
      {renderLabelPopover(
        state.selectedEdge.label,
        (next) => controller.updateSelectedEdge({ label: next }),
        t["com.myoxus.flowchart.toolbar.edge-label"](),
      )}
      <Divider orientation="vertical" />
      <ToolbarQuickGroup>
        {ARCHITECTURE_PORTS.map((port) => (
          <Button
            key={`src-${port}`}
            variant={
              state.selectedEdge?.fromPort === port ? "secondary" : "plain"
            }
            size="small"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              controller.updateSelectedEdge({ fromPort: port });
            }}
          >
            {port}
          </Button>
        ))}
      </ToolbarQuickGroup>
      <ArrowRightBigIcon />
      <ToolbarQuickGroup>
        {ARCHITECTURE_PORTS.map((port) => (
          <Button
            key={`dst-${port}`}
            variant={
              state.selectedEdge?.toPort === port ? "secondary" : "plain"
            }
            size="small"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              controller.updateSelectedEdge({ toPort: port });
            }}
          >
            {port}
          </Button>
        ))}
      </ToolbarQuickGroup>
      <Divider orientation="vertical" />
      <ToolbarQuickGroup>
        {(
          [
            { fromArrow: false, toArrow: true, label: "→" },
            { fromArrow: true, toArrow: false, label: "←" },
            { fromArrow: true, toArrow: true, label: "↔" },
            { fromArrow: false, toArrow: false, label: "—" },
          ] as const
        ).map((dir) => {
          const active =
            state.selectedEdge?.fromArrow === dir.fromArrow &&
            state.selectedEdge?.toArrow === dir.toArrow;
          return (
            <Button
              key={dir.label}
              variant={active ? "secondary" : "plain"}
              size="small"
              aria-pressed={active}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                controller.updateSelectedEdge({
                  fromArrow: dir.fromArrow,
                  toArrow: dir.toArrow,
                });
              }}
            >
              {dir.label}
            </Button>
          );
        })}
      </ToolbarQuickGroup>
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-delete"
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
      <Button variant="plain" size="small" disabled prefix={<EditIcon />}>
        {t["com.myoxus.editor.mermaid.architecture-service"]()}
      </Button>
      <Button
        variant="plain"
        size="small"
        disabled
        prefix={<ArrowLeftRightIcon />}
      >
        {t["com.myoxus.diagram.studio.architecture.ports"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectionKind === "none"}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="architecture-ribbon-delete"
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
      ariaLabel={t["com.myoxus.diagram.studio.architecture.label"]()}
      toolbarTestId="architecture-studio-toolbar"
      testIdPrefix="architecture"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="architecture"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "Architecture")}
      onExportSvg={() => void controller.exportSvg(docTitle || "Architecture")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={
        state.selectionKind === "none" &&
        state.nodeCount === 0 &&
        state.subgraphCount === 0
      }
      blankHint={t["com.myoxus.diagram.studio.architecture.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
