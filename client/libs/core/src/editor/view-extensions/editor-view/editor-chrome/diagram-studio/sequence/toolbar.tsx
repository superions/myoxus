// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftBigIcon,
  ArrowLeftRightIcon,
  ArrowRightBigIcon,
  CheckIcon,
  ChevronDownIcon,
  CircleUserIcon,
  CylinderIcon,
  DeleteIcon,
  EditIcon,
  FlipDirectionIcon,
  GitBranchIcon,
  GroupIcon,
  LayersIcon,
  LineStyleIcon,
  MessageSquareTextIcon,
  PlusIcon,
  ServerCogIcon,
  ShieldIcon,
  SquareIcon,
  StartNumberingIcon,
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
  ToolbarQuickGroup,
} from "@myoxus/ui-facade";
import type {
  MermaidSequenceControlKind,
  MermaidSequenceMessageArrow,
  MermaidSequenceNotePlacement,
  SequenceParticipantType,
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
import { SequenceStudioController } from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

const SEQUENCE_ARROW_OPTIONS: ReadonlyArray<{
  readonly arrow: MermaidSequenceMessageArrow;
  readonly label: string;
}> = [
  { arrow: "->>", label: "Sync call (->>)" },
  { arrow: "-->>", label: "Reply (-->>)" },
  { arrow: "->", label: "Solid line (->)" },
  { arrow: "-->", label: "Dashed line (-->)" },
  { arrow: "-)", label: "Async (-))" },
  { arrow: "--)", label: "Dashed async (--))" },
  { arrow: "-x", label: "Lost / Cross (-x)" },
  { arrow: "--x", label: "Dashed cross (--x)" },
  { arrow: "<<->>", label: "Bidirectional (<<->>)" },
  { arrow: "<<-->>", label: "Bidirectional dashed (<<-->>)" },
];

const SEQUENCE_FRAGMENT_OPTIONS: ReadonlyArray<{
  readonly kind: MermaidSequenceControlKind;
  readonly labelKey:
    | "com.myoxus.editor.mermaid.sequence-fragment-kind-alt"
    | "com.myoxus.editor.mermaid.sequence-fragment-kind-opt"
    | "com.myoxus.editor.mermaid.sequence-fragment-kind-loop"
    | "com.myoxus.editor.mermaid.sequence-fragment-kind-par"
    | "com.myoxus.editor.mermaid.sequence-fragment-kind-critical"
    | "com.myoxus.editor.mermaid.sequence-fragment-kind-break";
}> = [
  {
    kind: "alt",
    labelKey: "com.myoxus.editor.mermaid.sequence-fragment-kind-alt",
  },
  {
    kind: "opt",
    labelKey: "com.myoxus.editor.mermaid.sequence-fragment-kind-opt",
  },
  {
    kind: "loop",
    labelKey: "com.myoxus.editor.mermaid.sequence-fragment-kind-loop",
  },
  {
    kind: "par",
    labelKey: "com.myoxus.editor.mermaid.sequence-fragment-kind-par",
  },
  {
    kind: "critical",
    labelKey: "com.myoxus.editor.mermaid.sequence-fragment-kind-critical",
  },
  {
    kind: "break",
    labelKey: "com.myoxus.editor.mermaid.sequence-fragment-kind-break",
  },
];

function participantTypeIcon(type: SequenceParticipantType) {
  switch (type) {
    case "actor":
      return <UserIcon />;
    case "boundary":
      return <ShieldIcon />;
    case "control":
      return <ServerCogIcon />;
    case "entity":
      return <CircleUserIcon />;
    case "database":
      return <CylinderIcon />;
    case "collections":
      return <LayersIcon />;
    case "queue":
      return <ArrowRightBigIcon />;
    default:
      return <SquareIcon />;
  }
}

export interface SequenceStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

export function SequenceStudioToolbar({
  editor,
  doc,
  readonly = false,
}: SequenceStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(
    () => new SequenceStudioController(editor),
    [editor],
  );
  useEffect(() => () => controller.dispose(), [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  const [participantsOpen, setParticipantsOpen] = useState(false);
  const [messageOpen, setMessageOpen] = useState(false);
  const [blocksOpen, setBlocksOpen] = useState(false);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [labelOpen, setLabelOpen] = useState(false);
  const [labelDraft, setLabelDraft] = useState("");
  const [msgFrom, setMsgFrom] = useState("");
  const [msgTo, setMsgTo] = useState("");
  const [msgArrow, setMsgArrow] = useState<MermaidSequenceMessageArrow>("->>");
  const [msgLabel, setMsgLabel] = useState("Request");

  const closePopovers = useCallback(() => {
    setParticipantsOpen(false);
    setMessageOpen(false);
    setBlocksOpen(false);
    setSourceOpen(false);
    setLabelOpen(false);
  }, []);

  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const selectionIdentity =
    state.selectedParticipant?.sourceKey ??
    state.selectedMessage?.id ??
    state.selectedNote?.id ??
    state.selectedFragment?.id ??
    state.selectedBackground?.id ??
    state.selectionKind;

  useEffect(() => {
    setLabelOpen(false);
  }, [selectionIdentity]);

  const participantItems = useMemo(
    () =>
      (
        [
          {
            id: "participant",
            label: t["com.myoxus.editor.mermaid.option-participant"](),
          },
          { id: "actor", label: t["com.myoxus.editor.mermaid.option-actor"]() },
          { id: "boundary", label: "Boundary" },
          { id: "control", label: "Control" },
          { id: "entity", label: t["com.myoxus.editor.mermaid.er-entity"]() },
          { id: "database", label: "Database" },
          { id: "collections", label: "Collections" },
          { id: "queue", label: "Queue" },
        ] as const
      ).map((item) => ({
        id: item.id,
        label: item.label,
        icon: participantTypeIcon(item.id),
        active: state.selectedParticipant?.type === item.id,
      })),
    [state.selectedParticipant?.type, t],
  );

  const blockItems = useMemo(
    () => [
      ...SEQUENCE_FRAGMENT_OPTIONS.map((item) => ({
        id: `fragment:${item.kind}`,
        label: t[item.labelKey](),
        icon: <GitBranchIcon />,
      })),
      {
        id: "note",
        label: t["com.myoxus.editor.mermaid.sequence-note"](),
        icon: <MessageSquareTextIcon />,
        disabled: state.participants.length === 0,
      },
      {
        id: "box",
        label: t["com.myoxus.editor.mermaid.sequence-box"](),
        icon: <GroupIcon />,
      },
      {
        id: "rect",
        label: t["com.myoxus.editor.mermaid.sequence-rect"](),
        icon: <SquareIcon />,
      },
    ],
    [state.participants.length, t],
  );

  const openMessageBuilder = () => {
    const first =
      state.selectedParticipantIds[0] ?? state.participants[0]?.id ?? "";
    const second =
      state.selectedParticipantIds[1] ??
      state.participants.find((p) => p.id !== first)?.id ??
      first;
    setMsgFrom(first);
    setMsgTo(second);
    setMsgArrow("->>");
    setMsgLabel("Request");
    setMessageOpen(true);
  };

  const primaryTools = (
    <>
      <Popover
        opened={participantsOpen}
        onChange={setParticipantsOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={participantsOpen ? "secondary" : "plain"}
            size="default"
            prefix={<UsersIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="sequence-ribbon-participants"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !participantsOpen;
              closePopovers();
              setParticipantsOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.sequence.participants"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.sequence.participants"]()}
            items={participantItems.map((item) => ({
              ...item,
              active: false,
            }))}
            testIdPrefix="sequence-insert-participant"
            onPick={(id) => {
              controller.addParticipant(id as SequenceParticipantType);
              setParticipantsOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Popover
        opened={messageOpen}
        onChange={setMessageOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={messageOpen ? "secondary" : "plain"}
            size="default"
            prefix={<ArrowRightBigIcon />}
            suffix={<ChevronDownIcon />}
            disabled={state.participants.length === 0}
            data-testid="sequence-ribbon-message"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !messageOpen;
              closePopovers();
              if (next) openMessageBuilder();
            }}
          >
            {t["com.myoxus.editor.mermaid.sequence-message"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.standard}
            data-testid="sequence-message-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.editor.mermaid.sequence-message"]()}
            </MyoxusText>
            <Group gap="xs" wrap="nowrap">
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={state.participants.map((p) => (
                  <MenuItem
                    key={p.id}
                    suffixIcon={msgFrom === p.id ? <CheckIcon /> : undefined}
                    onClick={() => setMsgFrom(p.id)}
                  >
                    {p.label}
                  </MenuItem>
                ))}
              >
                <Button
                  variant="secondary"
                  size="small"
                  suffix={<ChevronDownIcon />}
                  data-testid="sequence-message-from"
                >
                  <MyoxusText
                    component="span"
                    truncate
                    maw={DIAGRAM_LABEL_MAW.xs}
                  >
                    {state.participants.find((p) => p.id === msgFrom)?.label ??
                      msgFrom}
                  </MyoxusText>
                </Button>
              </Menu>
              <ArrowRightBigIcon />
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={state.participants.map((p) => (
                  <MenuItem
                    key={p.id}
                    suffixIcon={msgTo === p.id ? <CheckIcon /> : undefined}
                    onClick={() => setMsgTo(p.id)}
                  >
                    {p.label}
                  </MenuItem>
                ))}
              >
                <Button
                  variant="secondary"
                  size="small"
                  suffix={<ChevronDownIcon />}
                  data-testid="sequence-message-to"
                >
                  <MyoxusText
                    component="span"
                    truncate
                    maw={DIAGRAM_LABEL_MAW.xs}
                  >
                    {state.participants.find((p) => p.id === msgTo)?.label ??
                      msgTo}
                  </MyoxusText>
                </Button>
              </Menu>
            </Group>
            <Menu
              noPortal
              contentOptions={{ align: "start" }}
              items={SEQUENCE_ARROW_OPTIONS.map((opt) => (
                <MenuItem
                  key={opt.arrow}
                  suffixIcon={
                    msgArrow === opt.arrow ? <CheckIcon /> : undefined
                  }
                  onClick={() => setMsgArrow(opt.arrow)}
                >
                  {opt.label}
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
                data-testid="sequence-message-arrow"
              >
                {SEQUENCE_ARROW_OPTIONS.find((o) => o.arrow === msgArrow)
                  ?.label ?? msgArrow}
              </Button>
            </Menu>
            <Group gap="xs" wrap="nowrap">
              <MyoxusTextInput
                value={msgLabel}
                onChange={setMsgLabel}
                placeholder={t["com.myoxus.editor.mermaid.sequence-message"]()}
                data-testid="sequence-message-label-input"
                onKeyDown={(event) => {
                  if (event.key === "Enter" && msgFrom && msgTo) {
                    controller.addMessage({
                      from: msgFrom,
                      to: msgTo,
                      arrow: msgArrow,
                      label: msgLabel,
                    });
                    setMessageOpen(false);
                  }
                }}
              />
              <Button
                variant="primary"
                size="small"
                disabled={!msgFrom || !msgTo}
                data-testid="sequence-message-add-confirm"
                onClick={() => {
                  controller.addMessage({
                    from: msgFrom,
                    to: msgTo,
                    arrow: msgArrow,
                    label: msgLabel,
                  });
                  setMessageOpen(false);
                }}
              >
                {t["com.myoxus.editor.mermaid.architecture-add"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

      <Popover
        opened={blocksOpen}
        onChange={setBlocksOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={blocksOpen ? "secondary" : "plain"}
            size="default"
            prefix={<GitBranchIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="sequence-ribbon-blocks"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !blocksOpen;
              closePopovers();
              setBlocksOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.sequence.blocks"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.sequence.blocks"]()}
            items={blockItems}
            testIdPrefix="sequence-insert-block"
            onPick={(id) => {
              if (id === "note") {
                controller.addNote("over", "Note");
              } else if (id === "box") {
                controller.addBox();
              } else if (id === "rect") {
                controller.addRect();
              } else if (id.startsWith("fragment:")) {
                controller.addFragment(
                  id.slice("fragment:".length) as MermaidSequenceControlKind,
                );
              }
              setBlocksOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Divider orientation="vertical" />

      <Button
        variant={state.autonumber ? "secondary" : "plain"}
        size="default"
        prefix={<StartNumberingIcon />}
        aria-pressed={state.autonumber}
        data-testid="sequence-ribbon-autonumber"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.toggleAutonumber();
        }}
      >
        {t["com.myoxus.editor.mermaid.sequence-autonumber"]()}
      </Button>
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
          data-testid="sequence-ribbon-edit-label"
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
            data-testid="sequence-label-input"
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
            data-testid="sequence-label-apply"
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

  const secondaryTools = state.selectedParticipant ? (
    <>
      {renderLabelPopover(
        state.selectedParticipant.label,
        (next) => controller.editSelectedParticipant({ label: next }),
        t["com.myoxus.editor.mermaid.sequence-alias"](),
      )}
      <Menu
        contentOptions={{ align: "start" }}
        items={participantItems.map((item) => (
          <MenuItem
            key={item.id}
            prefixIcon={item.icon}
            suffixIcon={item.active ? <CheckIcon /> : undefined}
            data-testid={`sequence-change-participant-${item.id}`}
            onClick={() =>
              controller.editSelectedParticipant({
                type: item.id as SequenceParticipantType,
              })
            }
          >
            {item.label}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={participantTypeIcon(state.selectedParticipant.type)}
          suffix={<ChevronDownIcon />}
          data-testid="sequence-ribbon-participant-type"
          onMouseDown={keepEditorFocus}
        >
          {participantItems.find(
            (i) => i.id === state.selectedParticipant?.type,
          )?.label ?? state.selectedParticipant.type}
        </Button>
      </Menu>

      <Divider orientation="vertical" />

      <IconButton
        variant="plain"
        size="small"
        disabled={!state.selectedParticipant.canMoveLeft}
        aria-label={t["com.myoxus.editor.table.move-left"]()}
        tooltip={t["com.myoxus.editor.table.move-left"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="sequence-ribbon-move-left"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.moveSelectedParticipant("left");
        }}
      >
        <ArrowLeftBigIcon />
      </IconButton>
      <IconButton
        variant="plain"
        size="small"
        disabled={!state.selectedParticipant.canMoveRight}
        aria-label={t["com.myoxus.editor.table.move-right"]()}
        tooltip={t["com.myoxus.editor.table.move-right"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="sequence-ribbon-move-right"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.moveSelectedParticipant("right");
        }}
      >
        <ArrowRightBigIcon />
      </IconButton>

      <Divider orientation="vertical" />

      <Button
        variant="plain"
        size="small"
        prefix={<MessageSquareTextIcon />}
        data-testid="sequence-ribbon-add-note-for-selected"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.addNote("over", "Note");
        }}
      >
        {t["com.myoxus.editor.mermaid.sequence-note"]()}
      </Button>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="sequence-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedMessage ? (
    <>
      {renderLabelPopover(
        state.selectedMessage.label,
        (next) => controller.editSelectedMessage({ label: next }),
        t["com.myoxus.editor.mermaid.sequence-message"](),
      )}
      <Menu
        contentOptions={{ align: "start" }}
        items={SEQUENCE_ARROW_OPTIONS.map((opt) => (
          <MenuItem
            key={opt.arrow}
            suffixIcon={
              state.selectedMessage?.arrow === opt.arrow ? (
                <CheckIcon />
              ) : undefined
            }
            data-testid={`sequence-edge-arrow-${opt.arrow}`}
            onClick={() => controller.editSelectedMessage({ arrow: opt.arrow })}
          >
            {opt.label}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={<LineStyleIcon />}
          suffix={<ChevronDownIcon />}
          data-testid="sequence-ribbon-message-arrow"
          onMouseDown={keepEditorFocus}
        >
          {state.selectedMessage.arrow}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["com.myoxus.editor.mermaid.sequence-direction-flip"]()}
        tooltip={t["com.myoxus.editor.mermaid.sequence-direction-flip"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="sequence-ribbon-message-flip"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.flipSelectedMessage();
        }}
      >
        <FlipDirectionIcon />
      </IconButton>

      <Divider orientation="vertical" />

      <ToolbarQuickGroup>
        {(
          [
            {
              value: undefined,
              label: t["com.myoxus.editor.mermaid.option-default"](),
            },
            { value: "+" as const, label: "+ Activate" },
            { value: "-" as const, label: "- Deactivate" },
          ] as const
        ).map((item) => {
          const active = state.selectedMessage?.activation === item.value;
          return (
            <Button
              key={item.value ?? "none"}
              variant={active ? "secondary" : "plain"}
              size="small"
              aria-pressed={active}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                controller.editSelectedMessage({ activation: item.value });
              }}
            >
              {item.label}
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
        data-testid="sequence-ribbon-delete"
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
        (next) => controller.editSelectedNote({ label: next }),
        t["com.myoxus.editor.mermaid.sequence-note"](),
      )}
      <ToolbarQuickGroup>
        {(["left of", "over", "right of"] as const).map((placement) => {
          const active = state.selectedNote?.placement === placement;
          return (
            <Button
              key={placement}
              variant={active ? "secondary" : "plain"}
              size="small"
              aria-pressed={active}
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                controller.editSelectedNote({
                  placement: placement as MermaidSequenceNotePlacement,
                });
              }}
            >
              {placement}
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
        data-testid="sequence-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedFragment ? (
    <>
      {renderLabelPopover(
        state.selectedFragment.label,
        (next) => controller.editSelectedFragment({ label: next }),
        t["com.myoxus.editor.mermaid.sequence-fragment"](),
      )}
      <Menu
        contentOptions={{ align: "start" }}
        items={SEQUENCE_FRAGMENT_OPTIONS.map((opt) => (
          <MenuItem
            key={opt.kind}
            suffixIcon={
              state.selectedFragment?.kind === opt.kind ? (
                <CheckIcon />
              ) : undefined
            }
            onClick={() => controller.editSelectedFragment({ kind: opt.kind })}
          >
            {t[opt.labelKey]()}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={<GitBranchIcon />}
          suffix={<ChevronDownIcon />}
          onMouseDown={keepEditorFocus}
        >
          {state.selectedFragment.kind}
        </Button>
      </Menu>
      {state.selectedFragment.canAddBranch && (
        <Button
          variant="plain"
          size="small"
          prefix={<PlusIcon />}
          data-testid="sequence-ribbon-add-branch"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            controller.addBranchToSelectedFragment();
          }}
        >
          {t["com.myoxus.editor.mermaid.sequence-branch"]()}
        </Button>
      )}
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="sequence-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedBackground ? (
    <>
      {state.selectedBackground.kind === "box" &&
        renderLabelPopover(
          state.selectedBackground.label,
          (next) => controller.editSelectedBackground({ label: next }),
          t["com.myoxus.editor.mermaid.sequence-box"](),
        )}
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="sequence-ribbon-delete"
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
        {t["com.myoxus.editor.mermaid.sequence-alias"]()}
      </Button>
      <Button
        variant="plain"
        size="small"
        disabled={state.selectedParticipantIds.length !== 2}
        prefix={<ArrowLeftRightIcon />}
        data-testid="sequence-ribbon-quick-connect"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          if (state.selectedParticipantIds.length === 2) {
            controller.addMessage({
              from: state.selectedParticipantIds[0]!,
              to: state.selectedParticipantIds[1]!,
            });
          }
        }}
      >
        {t["com.myoxus.editor.mermaid.sequence-message"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectionKind === "none"}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="sequence-ribbon-delete"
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
      ariaLabel={t["com.myoxus.diagram.studio.sequence.label"]()}
      toolbarTestId="sequence-studio-toolbar"
      testIdPrefix="sequence"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="sequenceDiagram"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "Sequence")}
      onExportSvg={() => void controller.exportSvg(docTitle || "Sequence")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={
        state.selectionKind === "none" && state.participants.length === 0
      }
      blankHint={t["com.myoxus.diagram.studio.sequence.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
