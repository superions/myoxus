// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowRightBigIcon,
  CheckIcon,
  ChevronDownIcon,
  CodeIcon,
  CubePanelIcon,
  DeleteIcon,
  EditIcon,
  FlipDirectionIcon,
  GroupIcon,
  LayersIcon,
  LayoutIcon,
  LineStyleIcon,
  ListChecksIcon,
  MessageSquareTextIcon,
  PlusIcon,
  ServerIcon,
  ShieldIcon,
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
  ClassStudioController,
  type ClassDirection,
  type ClassMemberClassifier,
  type ClassMemberVisibility,
  type ClassRelationPresetKey,
} from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

const CLASS_DIRECTIONS: readonly ClassDirection[] = ["TB", "LR", "BT", "RL"];

const CLASS_VISIBILITIES: readonly ClassMemberVisibility[] = [
  "+",
  "-",
  "#",
  "~",
];

const CLASS_ANNOTATIONS = [
  { id: "", label: "Class" },
  { id: "interface", label: "«interface»" },
  { id: "abstract", label: "«abstract»" },
  { id: "enumeration", label: "«enumeration»" },
  { id: "service", label: "«service»" },
] as const;

const CLASS_RELATION_OPTIONS: ReadonlyArray<{
  readonly preset: ClassRelationPresetKey;
  readonly label: string;
}> = [
  { preset: "directed", label: "Association (-->)" },
  { preset: "inheritance", label: "Inheritance (--|>)" },
  { preset: "realization", label: "Realization (..|>)" },
  { preset: "composition", label: "Composition (*--)" },
  { preset: "aggregation", label: "Aggregation (o--)" },
  { preset: "dependency", label: "Dependency (..>)" },
  { preset: "association", label: "Link (--)" },
];

export interface ClassStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

export function ClassStudioToolbar({
  editor,
  doc,
  readonly = false,
}: ClassStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(() => new ClassStudioController(editor), [editor]);
  useEffect(() => () => controller.dispose(), [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  const [typesOpen, setTypesOpen] = useState(false);
  const [membersOpen, setMembersOpen] = useState(false);
  const [relOpen, setRelOpen] = useState(false);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [editOpen, setEditOpen] = useState(false);

  const [labelDraft, setLabelDraft] = useState("");
  const [genericDraft, setGenericDraft] = useState("");
  const [annotationDraft, setAnnotationDraft] = useState("");
  const [cardFromDraft, setCardFromDraft] = useState("");
  const [cardToDraft, setCardToDraft] = useState("");

  const [memberKind, setMemberKind] = useState<"attribute" | "operation">(
    "attribute",
  );
  const [memberVis, setMemberVis] = useState<ClassMemberVisibility>("+");
  const [memberName, setMemberName] = useState("");
  const [memberType, setMemberType] = useState("string");
  const [memberParams, setMemberParams] = useState("");
  const [memberClassifier, setMemberClassifier] =
    useState<ClassMemberClassifier>("");

  const [relFrom, setRelFrom] = useState("");
  const [relTo, setRelTo] = useState("");
  const [relPreset, setRelPreset] =
    useState<ClassRelationPresetKey>("directed");
  const [relLabel, setRelLabel] = useState("");

  const closePopovers = useCallback(() => {
    setTypesOpen(false);
    setMembersOpen(false);
    setRelOpen(false);
    setSourceOpen(false);
    setEditOpen(false);
  }, []);

  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );
  const canConnectTwo =
    !effectiveReadonly && state.selectedClassSourceIds.length === 2;
  const canOpenRel = !effectiveReadonly && state.classes.length >= 2;

  const selectionIdentity =
    state.selectedClass?.sourceKey ??
    state.selectedRelation?.id ??
    state.selectedNamespace?.sourceKey ??
    state.selectedNote?.id ??
    state.selectionKind;

  useEffect(() => {
    setEditOpen(false);
    setMembersOpen(false);
  }, [selectionIdentity]);

  const submitNewMember = () => {
    if (!memberName.trim()) return;
    const ok = controller.addMember({
      kind: memberKind,
      visibility: memberVis,
      name: memberName,
      type: memberKind === "attribute" ? memberType : "",
      parameters: memberKind === "operation" ? memberParams : "",
      returnType: memberKind === "operation" ? memberType : "",
      classifier: memberClassifier,
    });
    if (ok) {
      setMemberName("");
      setMemberParams("");
    }
  };

  const typeGalleryItems = useMemo(
    () => [
      {
        id: "class:",
        label: t["com.myoxus.editor.mermaid.class-add-class"](),
        icon: <CubePanelIcon />,
      },
      {
        id: "class:interface",
        label: "«interface»",
        icon: <ShieldIcon />,
      },
      {
        id: "class:abstract",
        label: "«abstract»",
        icon: <LayersIcon />,
      },
      {
        id: "class:enumeration",
        label: "«enumeration»",
        icon: <ListChecksIcon />,
      },
      {
        id: "class:service",
        label: "«service»",
        icon: <ServerIcon />,
      },
      {
        id: "namespace",
        label: t["com.myoxus.editor.mermaid.class-empty-namespace"](),
        icon: <GroupIcon />,
      },
      {
        id: "note",
        label: t["com.myoxus.editor.mermaid.class-add-note"](),
        icon: <MessageSquareTextIcon />,
      },
    ],
    [t],
  );

  const openRelBuilder = () => {
    const first =
      state.selectedClass?.sourceId ??
      state.selectedClassSourceIds[0] ??
      state.classes[0]?.sourceId ??
      "";
    const second =
      state.selectedClassSourceIds[1] ??
      state.classes.find((c) => c.sourceId !== first)?.sourceId ??
      first;
    setRelFrom(first);
    setRelTo(second);
    setRelPreset("directed");
    setRelLabel("");
    setRelOpen(true);
  };

  const primaryTools = (
    <>
      <Popover
        opened={typesOpen}
        onChange={setTypesOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={typesOpen ? "secondary" : "plain"}
            size="default"
            prefix={<CubePanelIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="class-ribbon-types"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !typesOpen;
              closePopovers();
              setTypesOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.class.types"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.class.types"]()}
            items={typeGalleryItems}
            testIdPrefix="class-insert-type"
            onPick={(id) => {
              if (id === "namespace") {
                controller.addNamespace();
              } else if (id === "note") {
                controller.addNote();
              } else if (id.startsWith("class:")) {
                controller.addClassType(id.slice("class:".length));
              }
              setTypesOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Popover
        opened={membersOpen}
        onChange={setMembersOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={membersOpen ? "secondary" : "plain"}
            size="default"
            prefix={<CodeIcon />}
            suffix={<ChevronDownIcon />}
            disabled={!state.selectedClass}
            data-testid="class-ribbon-members"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !membersOpen;
              closePopovers();
              setMemberName("");
              setMemberType("string");
              setMemberParams("");
              setMemberClassifier("");
              setMembersOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.class.members"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.wide}
            data-testid="class-members-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.diagram.studio.class.members"]()}
            </MyoxusText>
            {state.selectedClass && state.selectedClass.members.length > 0 && (
              <Stack gap="2xs">
                {state.selectedClass.members.map((member) => (
                  <Group
                    key={member.id}
                    justify="space-between"
                    gap="xs"
                    wrap="nowrap"
                  >
                    <MyoxusText truncate fallbackSlot="body-small">
                      {member.raw}
                    </MyoxusText>
                    <IconButton
                      variant="plain"
                      size="small"
                      aria-label={t["Delete"]()}
                      data-testid={`class-member-del-${member.name}`}
                      onClick={() => controller.deleteMember(member.id)}
                    >
                      <DeleteIcon />
                    </IconButton>
                  </Group>
                ))}
              </Stack>
            )}
            <Divider />
            <Group justify="space-between" gap="xs" wrap="nowrap">
              <ToolbarQuickGroup>
                <Button
                  variant={memberKind === "attribute" ? "secondary" : "plain"}
                  size="small"
                  data-testid="class-member-kind-attr"
                  onClick={() => setMemberKind("attribute")}
                >
                  {t["com.myoxus.editor.mermaid.class-attribute"]()}
                </Button>
                <Button
                  variant={memberKind === "operation" ? "secondary" : "plain"}
                  size="small"
                  data-testid="class-member-kind-op"
                  onClick={() => setMemberKind("operation")}
                >
                  {t["com.myoxus.editor.mermaid.class-operation"]()}
                </Button>
              </ToolbarQuickGroup>
              <ToolbarQuickGroup>
                {CLASS_VISIBILITIES.map((vis) => (
                  <Button
                    key={vis}
                    variant={memberVis === vis ? "secondary" : "plain"}
                    size="small"
                    onClick={() => setMemberVis(vis)}
                  >
                    {vis}
                  </Button>
                ))}
              </ToolbarQuickGroup>
            </Group>
            <Group gap="xs" wrap="nowrap">
              <MyoxusTextInput
                value={memberName}
                onChange={setMemberName}
                placeholder={
                  memberKind === "operation" ? "findById" : "fieldName"
                }
                data-testid="class-member-name-input"
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    submitNewMember();
                  }
                }}
              />
              <MyoxusTextInput
                value={memberType}
                onChange={setMemberType}
                placeholder={memberKind === "operation" ? "void" : "string"}
                data-testid="class-member-type-input"
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    submitNewMember();
                  }
                }}
              />
            </Group>
            {memberKind === "operation" && (
              <MyoxusTextInput
                value={memberParams}
                onChange={setMemberParams}
                placeholder="id: string"
                data-testid="class-member-params-input"
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    submitNewMember();
                  }
                }}
              />
            )}
            <Group justify="space-between" gap="xs" wrap="nowrap">
              <ToolbarQuickGroup>
                {(
                  [
                    {
                      value: "" as const,
                      label: t["com.myoxus.editor.mermaid.option-default"](),
                    },
                    { value: "static" as const, label: "Static $" },
                    { value: "abstract" as const, label: "Abstract *" },
                  ] as const
                ).map((item) => (
                  <Button
                    key={item.value || "plain"}
                    variant={
                      memberClassifier === item.value ? "secondary" : "plain"
                    }
                    size="small"
                    onClick={() => setMemberClassifier(item.value)}
                  >
                    {item.label}
                  </Button>
                ))}
              </ToolbarQuickGroup>
              <Button
                variant="primary"
                size="small"
                disabled={!memberName.trim()}
                data-testid="class-member-add-confirm"
                onClick={submitNewMember}
              >
                {t["com.myoxus.editor.mermaid.architecture-add"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

      {canConnectTwo ? (
        <Button
          variant="secondary"
          size="default"
          prefix={<ArrowRightBigIcon />}
          data-testid="class-ribbon-relations"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            controller.connectClasses({
              fromSourceId: state.selectedClassSourceIds[0]!,
              toSourceId: state.selectedClassSourceIds[1]!,
            });
          }}
        >
          {t["com.myoxus.diagram.studio.class.relations"]()}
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
              disabled={!canOpenRel}
              data-testid="class-ribbon-relations"
              onMouseDown={keepEditorFocus}
              onClick={(event) => {
                blurTarget(event);
                const next = !relOpen;
                closePopovers();
                if (next) openRelBuilder();
              }}
            >
              {t["com.myoxus.diagram.studio.class.relations"]()}
            </Button>
          </PopoverTarget>
          <PopoverContent>
            <Stack
              gap="xs"
              w={DIAGRAM_POPOVER_WIDTH.standard}
              data-testid="class-relation-popover"
            >
              <MyoxusText tone="secondary" typographySlot="caption">
                {t["com.myoxus.diagram.studio.class.relations"]()}
              </MyoxusText>
              <Group gap="xs" wrap="nowrap">
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={state.classes.map((cls) => (
                    <MenuItem
                      key={`from-${cls.sourceId}`}
                      suffixIcon={
                        relFrom === cls.sourceId ? <CheckIcon /> : undefined
                      }
                      onClick={() => setRelFrom(cls.sourceId)}
                    >
                      {cls.label}
                    </MenuItem>
                  ))}
                >
                  <Button
                    variant="secondary"
                    size="small"
                    suffix={<ChevronDownIcon />}
                    data-testid="class-rel-from"
                  >
                    <MyoxusText
                      component="span"
                      truncate
                      maw={DIAGRAM_LABEL_MAW.sm}
                    >
                      {state.classes.find((c) => c.sourceId === relFrom)
                        ?.label ?? relFrom}
                    </MyoxusText>
                  </Button>
                </Menu>
                <ArrowRightBigIcon />
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={state.classes.map((cls) => (
                    <MenuItem
                      key={`to-${cls.sourceId}`}
                      suffixIcon={
                        relTo === cls.sourceId ? <CheckIcon /> : undefined
                      }
                      onClick={() => setRelTo(cls.sourceId)}
                    >
                      {cls.label}
                    </MenuItem>
                  ))}
                >
                  <Button
                    variant="secondary"
                    size="small"
                    suffix={<ChevronDownIcon />}
                    data-testid="class-rel-to"
                  >
                    <MyoxusText
                      component="span"
                      truncate
                      maw={DIAGRAM_LABEL_MAW.sm}
                    >
                      {state.classes.find((c) => c.sourceId === relTo)?.label ??
                        relTo}
                    </MyoxusText>
                  </Button>
                </Menu>
              </Group>
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={CLASS_RELATION_OPTIONS.map((opt) => (
                  <MenuItem
                    key={opt.preset}
                    suffixIcon={
                      relPreset === opt.preset ? <CheckIcon /> : undefined
                    }
                    data-testid={`class-rel-preset-${opt.preset}`}
                    onClick={() => setRelPreset(opt.preset)}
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
                >
                  {CLASS_RELATION_OPTIONS.find((o) => o.preset === relPreset)
                    ?.label ?? relPreset}
                </Button>
              </Menu>
              <Group gap="xs" wrap="nowrap">
                <MyoxusTextInput
                  value={relLabel}
                  onChange={setRelLabel}
                  placeholder={t["com.myoxus.flowchart.toolbar.edge-label"]()}
                  data-testid="class-rel-label-input"
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && relFrom && relTo) {
                      controller.connectClasses({
                        fromSourceId: relFrom,
                        toSourceId: relTo,
                        preset: relPreset,
                        label: relLabel,
                      });
                      setRelOpen(false);
                    }
                  }}
                />
                <Button
                  variant="primary"
                  size="small"
                  disabled={!relFrom || !relTo}
                  data-testid="class-rel-add-confirm"
                  onClick={() => {
                    controller.connectClasses({
                      fromSourceId: relFrom,
                      toSourceId: relTo,
                      preset: relPreset,
                      label: relLabel,
                    });
                    setRelOpen(false);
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
        items={CLASS_DIRECTIONS.map((dir) => (
          <MenuItem
            key={dir}
            suffixIcon={state.direction === dir ? <CheckIcon /> : undefined}
            data-testid={`class-direction-${dir}`}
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
          data-testid="class-ribbon-direction"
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
        data-testid="class-ribbon-auto-layout"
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

  const secondaryTools = state.selectedClass ? (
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
            data-testid="class-ribbon-edit-class"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !editOpen;
              closePopovers();
              setLabelDraft(state.selectedClass?.label ?? "");
              setGenericDraft(state.selectedClass?.genericType ?? "");
              setAnnotationDraft(state.selectedClass?.annotation ?? "");
              setEditOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {state.selectedClass.label}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          {(() => {
            const submitClassEdit = () => {
              controller.editSelectedClass({
                label: labelDraft,
                genericType: genericDraft,
                annotation: annotationDraft,
              });
              setEditOpen(false);
            };
            return (
              <Stack
                gap="xs"
                w={DIAGRAM_POPOVER_WIDTH.md}
                data-testid="class-edit-popover"
              >
                <MyoxusTextInput
                  value={labelDraft}
                  onChange={setLabelDraft}
                  placeholder="Class name"
                  data-testid="class-label-input"
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      submitClassEdit();
                    }
                  }}
                />
                <MyoxusTextInput
                  value={genericDraft}
                  onChange={setGenericDraft}
                  placeholder={t["com.myoxus.editor.mermaid.class-generic"]()}
                  data-testid="class-generic-input"
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      submitClassEdit();
                    }
                  }}
                />
                <Menu
                  noPortal
                  contentOptions={{ align: "start" }}
                  items={CLASS_ANNOTATIONS.map((item) => (
                    <MenuItem
                      key={item.id || "none"}
                      suffixIcon={
                        annotationDraft === item.id ? <CheckIcon /> : undefined
                      }
                      onClick={() => setAnnotationDraft(item.id)}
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
                    suffix={<ChevronDownIcon />}
                  >
                    {CLASS_ANNOTATIONS.find((a) => a.id === annotationDraft)
                      ?.label ?? annotationDraft}
                  </Button>
                </Menu>
                <Group justify="flex-end">
                  <Button
                    variant="primary"
                    size="small"
                    data-testid="class-edit-apply"
                    onClick={submitClassEdit}
                  >
                    {t["com.myoxus.editor.mermaid.architecture-apply"]()}
                  </Button>
                </Group>
              </Stack>
            );
          })()}
        </PopoverContent>
      </Popover>

      <Button
        variant="plain"
        size="small"
        prefix={<PlusIcon />}
        data-testid="class-ribbon-quick-member"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          closePopovers();
          setMemberName("");
          setMemberType("string");
          setMemberParams("");
          setMemberClassifier("");
          setMembersOpen(true);
        }}
      >
        {t["com.myoxus.editor.mermaid.class-add-member"]()}
      </Button>

      {state.namespaces.length > 0 && (
        <Menu
          contentOptions={{ align: "start" }}
          items={
            <>
              <MenuItem
                suffixIcon={
                  !state.selectedClass.namespaceId ? <CheckIcon /> : undefined
                }
                onClick={() => controller.assignSelectedClassNamespace(null)}
              >
                {t["com.myoxus.editor.mermaid.option-default"]()}
              </MenuItem>
              {state.namespaces.map((ns) => (
                <MenuItem
                  key={ns.id}
                  suffixIcon={
                    state.selectedClass?.namespaceId === ns.id ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  onClick={() => controller.assignSelectedClassNamespace(ns.id)}
                >
                  {ns.label}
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
            data-testid="class-ribbon-namespace"
            onMouseDown={keepEditorFocus}
          >
            {state.namespaces.find(
              (ns) => ns.id === state.selectedClass?.namespaceId,
            )?.label ?? t["com.myoxus.editor.mermaid.class-empty-namespace"]()}
          </Button>
        </Menu>
      )}

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="class-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedRelation ? (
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
            data-testid="class-ribbon-edit-rel"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !editOpen;
              closePopovers();
              setLabelDraft(state.selectedRelation?.label ?? "");
              setCardFromDraft(state.selectedRelation?.fromCardinality ?? "");
              setCardToDraft(state.selectedRelation?.toCardinality ?? "");
              setEditOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {state.selectedRelation.label ||
                t["com.myoxus.flowchart.toolbar.edge-label"]()}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          {(() => {
            const submitRelEdit = () => {
              controller.editSelectedRelation({
                label: labelDraft,
                fromCardinality: cardFromDraft,
                toCardinality: cardToDraft,
              });
              setEditOpen(false);
            };
            return (
              <Stack
                gap="xs"
                w={DIAGRAM_POPOVER_WIDTH.md}
                data-testid="class-rel-edit-popover"
              >
                <MyoxusTextInput
                  value={labelDraft}
                  onChange={setLabelDraft}
                  placeholder={t["com.myoxus.flowchart.toolbar.edge-label"]()}
                  data-testid="class-rel-edit-label-input"
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      submitRelEdit();
                    }
                  }}
                />
                <Group gap="xs" wrap="nowrap">
                  <MyoxusTextInput
                    value={cardFromDraft}
                    onChange={setCardFromDraft}
                    placeholder="1"
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        submitRelEdit();
                      }
                    }}
                  />
                  <MyoxusTextInput
                    value={cardToDraft}
                    onChange={setCardToDraft}
                    placeholder="0..*"
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        submitRelEdit();
                      }
                    }}
                  />
                </Group>
                <Group justify="flex-end">
                  <Button
                    variant="primary"
                    size="small"
                    data-testid="class-rel-edit-apply"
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
        items={CLASS_RELATION_OPTIONS.map((opt) => (
          <MenuItem
            key={opt.preset}
            onClick={() =>
              controller.editSelectedRelation({ preset: opt.preset })
            }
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
          data-testid="class-ribbon-rel-preset"
          onMouseDown={keepEditorFocus}
        >
          {state.selectedRelation.kind}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["com.myoxus.editor.mermaid.sequence-direction-flip"]()}
        tooltip={t["com.myoxus.editor.mermaid.sequence-direction-flip"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="class-ribbon-rel-reverse"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.editSelectedRelation({ reverse: true });
        }}
      >
        <FlipDirectionIcon />
      </IconButton>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="class-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedNamespace ? (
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
            data-testid="class-ribbon-edit-namespace"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !editOpen;
              closePopovers();
              setLabelDraft(state.selectedNamespace?.label ?? "");
              setEditOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {state.selectedNamespace.label}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Group gap="xs" w={DIAGRAM_POPOVER_WIDTH.compact} wrap="nowrap">
            <MyoxusTextInput
              value={labelDraft}
              onChange={setLabelDraft}
              placeholder="Namespace"
              onKeyDown={(event) => {
                if (event.key === "Enter" && labelDraft.trim()) {
                  controller.editSelectedNamespace(labelDraft);
                  setEditOpen(false);
                }
              }}
            />
            <Button
              variant="primary"
              size="small"
              onClick={() => {
                controller.editSelectedNamespace(labelDraft);
                setEditOpen(false);
              }}
            >
              {t["com.myoxus.editor.mermaid.architecture-apply"]()}
            </Button>
          </Group>
        </PopoverContent>
      </Popover>
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="class-ribbon-delete"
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
            data-testid="class-ribbon-edit-note"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !editOpen;
              closePopovers();
              setLabelDraft(state.selectedNote?.text ?? "");
              setEditOpen(next);
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {state.selectedNote.text}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Group gap="xs" w={DIAGRAM_POPOVER_WIDTH.compact} wrap="nowrap">
            <MyoxusTextInput
              value={labelDraft}
              onChange={setLabelDraft}
              placeholder="Note"
              onKeyDown={(event) => {
                if (event.key === "Enter" && labelDraft.trim()) {
                  controller.editSelectedNote(labelDraft);
                  setEditOpen(false);
                }
              }}
            />
            <Button
              variant="primary"
              size="small"
              onClick={() => {
                controller.editSelectedNote(labelDraft);
                setEditOpen(false);
              }}
            >
              {t["com.myoxus.editor.mermaid.architecture-apply"]()}
            </Button>
          </Group>
        </PopoverContent>
      </Popover>
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="class-ribbon-delete"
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
      <Button variant="plain" size="small" disabled prefix={<CubePanelIcon />}>
        {t["com.myoxus.diagram.studio.class.types"]()}
      </Button>
      <Button variant="plain" size="small" disabled prefix={<CodeIcon />}>
        {t["com.myoxus.diagram.studio.class.members"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectionKind === "none"}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="class-ribbon-delete"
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
      ariaLabel={t["com.myoxus.diagram.studio.class.label"]()}
      toolbarTestId="class-studio-toolbar"
      testIdPrefix="class"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="classDiagram"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "class-diagram")}
      onExportSvg={() => void controller.exportSvg(docTitle || "class-diagram")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={state.nodeCount === 0}
      blankHint={t["com.myoxus.diagram.studio.class.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
