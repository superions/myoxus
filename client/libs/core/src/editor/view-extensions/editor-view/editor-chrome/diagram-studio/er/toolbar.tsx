// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftRightIcon,
  ArrowRightBigIcon,
  CheckIcon,
  ChevronDownIcon,
  DeleteIcon,
  EditIcon,
  FlipDirectionIcon,
  GroupIcon,
  KeyRoundIcon,
  LayoutIcon,
  PlusIcon,
  TableIcon,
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
import type {
  ErCardinality,
  ErDirection,
  ErKey,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import { blurTarget, DiagramStudioShell, keepEditorFocus } from "../shell";
import { ErStudioController } from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

const ER_DIRECTIONS: readonly ErDirection[] = ["TB", "LR", "BT", "RL"];

const ER_CARDINALITIES: ReadonlyArray<{
  readonly value: ErCardinality;
  readonly symbol: string;
  readonly labelKey:
    | "com.myoxus.editor.mermaid.er-exactly-one"
    | "com.myoxus.editor.mermaid.er-zero-or-one"
    | "com.myoxus.editor.mermaid.er-one-or-many"
    | "com.myoxus.editor.mermaid.er-zero-or-many";
}> = [
  {
    value: "exactly-one",
    symbol: "1",
    labelKey: "com.myoxus.editor.mermaid.er-exactly-one",
  },
  {
    value: "zero-or-one",
    symbol: "0..1",
    labelKey: "com.myoxus.editor.mermaid.er-zero-or-one",
  },
  {
    value: "one-or-many",
    symbol: "1..N",
    labelKey: "com.myoxus.editor.mermaid.er-one-or-many",
  },
  {
    value: "zero-or-many",
    symbol: "0..N",
    labelKey: "com.myoxus.editor.mermaid.er-zero-or-many",
  },
];

const ER_RELATION_PRESETS: ReadonlyArray<{
  readonly id: string;
  readonly label: string;
  readonly a: ErCardinality;
  readonly b: ErCardinality;
  readonly identification: "--" | "..";
}> = [
  {
    id: "1-to-n",
    label: "1 : 0..N (||--o{)",
    a: "exactly-one",
    b: "zero-or-many",
    identification: "--",
  },
  {
    id: "1-to-many",
    label: "1 : 1..N (||--|{)",
    a: "exactly-one",
    b: "one-or-many",
    identification: "--",
  },
  {
    id: "1-to-1",
    label: "1 : 1 (||--||)",
    a: "exactly-one",
    b: "exactly-one",
    identification: "--",
  },
  {
    id: "n-to-m",
    label: "0..N : 0..N (}o--o{)",
    a: "zero-or-many",
    b: "zero-or-many",
    identification: "--",
  },
  {
    id: "optional",
    label: "Non-identifying (||..o{)",
    a: "exactly-one",
    b: "zero-or-many",
    identification: "..",
  },
];

const ER_KEY_OPTIONS: readonly ErKey[] = ["PK", "FK", "UK"];

export interface ErStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

export function ErStudioToolbar({
  editor,
  doc,
  readonly = false,
}: ErStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(() => new ErStudioController(editor), [editor]);
  useEffect(() => () => controller.dispose(), [controller]);

  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );

  const [relOpen, setRelOpen] = useState(false);
  const [attrOpen, setAttrOpen] = useState(false);
  const [sourceOpen, setSourceOpen] = useState(false);
  const [labelOpen, setLabelOpen] = useState(false);
  const [labelDraft, setLabelDraft] = useState("");
  const [attrName, setAttrName] = useState("");
  const [attrType, setAttrType] = useState("string");
  const [attrKeys, setAttrKeys] = useState<ErKey[]>([]);
  const [relFrom, setRelFrom] = useState("");
  const [relTo, setRelTo] = useState("");
  const [relPreset, setRelPreset] = useState(ER_RELATION_PRESETS[0]!);
  const [relLabel, setRelLabel] = useState("has");

  const closePopovers = useCallback(() => {
    setRelOpen(false);
    setAttrOpen(false);
    setSourceOpen(false);
    setLabelOpen(false);
  }, []);

  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const selectionIdentity =
    state.selectedEntity?.sourceKey ??
    state.selectedRelationship?.id ??
    state.selectedSubgraph?.sourceKey ??
    state.selectionKind;

  useEffect(() => {
    setLabelOpen(false);
    setAttrOpen(false);
  }, [selectionIdentity]);

  const openRelPopover = () => {
    const first =
      state.selectedEntity?.id ??
      state.entities.find((e) => e.sourceKey === state.selectedEntityKeys[0])
        ?.id ??
      state.entities[0]?.id ??
      "";
    const second =
      state.entities.find((e) => e.sourceKey === state.selectedEntityKeys[1])
        ?.id ??
      state.entities.find((e) => e.id !== first)?.id ??
      first;
    setRelFrom(first);
    setRelTo(second);
    setRelPreset(ER_RELATION_PRESETS[0]!);
    setRelLabel("has");
    setRelOpen(true);
  };

  const toggleDraftKey = (key: ErKey) => {
    setAttrKeys((prev) =>
      prev.includes(key) ? prev.filter((k) => k !== key) : [...prev, key],
    );
  };

  const primaryTools = (
    <>
      <Button
        variant="plain"
        size="default"
        prefix={<TableIcon />}
        data-testid="er-ribbon-add-entity"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.addEntity();
        }}
      >
        {t["com.myoxus.editor.mermaid.er-entity"]()}
      </Button>

      <Popover
        opened={attrOpen}
        onChange={setAttrOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={attrOpen ? "secondary" : "plain"}
            size="default"
            prefix={<KeyRoundIcon />}
            suffix={<ChevronDownIcon />}
            disabled={!state.selectedEntity}
            data-testid="er-ribbon-attributes"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !attrOpen;
              closePopovers();
              setAttrName("");
              setAttrType("string");
              setAttrKeys([]);
              setAttrOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.er.attributes"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.lgPlus}
            data-testid="er-attributes-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.diagram.studio.er.attributes"]()}
            </MyoxusText>
            {state.selectedEntity &&
              state.selectedEntity.attributes.length > 0 && (
                <Stack gap="2xs">
                  {state.selectedEntity.attributes.map((attr) => (
                    <Group
                      key={attr.id}
                      justify="space-between"
                      align="center"
                      wrap="nowrap"
                      gap="xs"
                    >
                      <MyoxusText truncate fallbackSlot="body-small">
                        {`${attr.type} ${attr.name}`}
                      </MyoxusText>
                      <Group gap="2xs" wrap="nowrap">
                        {ER_KEY_OPTIONS.map((k) => (
                          <Button
                            key={k}
                            variant={
                              attr.keys.includes(k) ? "secondary" : "plain"
                            }
                            size="small"
                            onClick={() =>
                              controller.toggleAttributeKey(attr.id, k)
                            }
                          >
                            {k}
                          </Button>
                        ))}
                        <IconButton
                          variant="plain"
                          size="small"
                          aria-label={t["Delete"]()}
                          onClick={() => controller.deleteAttribute(attr.id)}
                        >
                          <DeleteIcon />
                        </IconButton>
                      </Group>
                    </Group>
                  ))}
                </Stack>
              )}
            <Divider />
            <Group gap="xs" wrap="nowrap">
              <MyoxusTextInput
                value={attrType}
                onChange={setAttrType}
                placeholder="string"
                data-testid="er-attr-type-input"
                onKeyDown={(event) => {
                  if (event.key === "Enter" && attrName.trim()) {
                    controller.addAttribute({
                      name: attrName,
                      type: attrType || "string",
                      keys: attrKeys,
                    });
                    setAttrName("");
                    setAttrKeys([]);
                  }
                }}
              />
              <MyoxusTextInput
                value={attrName}
                onChange={setAttrName}
                placeholder="column_name"
                data-testid="er-attr-name-input"
                onKeyDown={(event) => {
                  if (event.key === "Enter" && attrName.trim()) {
                    controller.addAttribute({
                      name: attrName,
                      type: attrType || "string",
                      keys: attrKeys,
                    });
                    setAttrName("");
                    setAttrKeys([]);
                  }
                }}
              />
            </Group>
            <Group justify="space-between" align="center" wrap="nowrap">
              <ToolbarQuickGroup>
                {ER_KEY_OPTIONS.map((k) => (
                  <Button
                    key={k}
                    variant={attrKeys.includes(k) ? "secondary" : "plain"}
                    size="small"
                    onClick={() => toggleDraftKey(k)}
                  >
                    {k}
                  </Button>
                ))}
              </ToolbarQuickGroup>
              <Button
                variant="primary"
                size="small"
                disabled={!attrName.trim()}
                data-testid="er-attr-add-confirm"
                onClick={() => {
                  controller.addAttribute({
                    name: attrName,
                    type: attrType || "string",
                    keys: attrKeys,
                  });
                  setAttrName("");
                  setAttrKeys([]);
                }}
              >
                {t["com.myoxus.editor.mermaid.architecture-add"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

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
            disabled={state.entities.length === 0}
            data-testid="er-ribbon-relationship"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !relOpen;
              closePopovers();
              if (next) openRelPopover();
            }}
          >
            {t["com.myoxus.editor.mermaid.er-relationship"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.standard}
            data-testid="er-relationship-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.editor.mermaid.er-relationship"]()}
            </MyoxusText>
            <Group gap="xs" wrap="nowrap">
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={state.entities.map((e) => (
                  <MenuItem
                    key={e.id}
                    suffixIcon={relFrom === e.id ? <CheckIcon /> : undefined}
                    onClick={() => setRelFrom(e.id)}
                  >
                    {e.label}
                  </MenuItem>
                ))}
              >
                <Button
                  variant="secondary"
                  size="small"
                  suffix={<ChevronDownIcon />}
                >
                  <MyoxusText
                    component="span"
                    truncate
                    maw={DIAGRAM_LABEL_MAW.xs}
                  >
                    {state.entities.find((e) => e.id === relFrom)?.label ??
                      relFrom}
                  </MyoxusText>
                </Button>
              </Menu>
              <ArrowRightBigIcon />
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={state.entities.map((e) => (
                  <MenuItem
                    key={e.id}
                    suffixIcon={relTo === e.id ? <CheckIcon /> : undefined}
                    onClick={() => setRelTo(e.id)}
                  >
                    {e.label}
                  </MenuItem>
                ))}
              >
                <Button
                  variant="secondary"
                  size="small"
                  suffix={<ChevronDownIcon />}
                >
                  <MyoxusText
                    component="span"
                    truncate
                    maw={DIAGRAM_LABEL_MAW.xs}
                  >
                    {state.entities.find((e) => e.id === relTo)?.label ?? relTo}
                  </MyoxusText>
                </Button>
              </Menu>
            </Group>
            <Menu
              noPortal
              contentOptions={{ align: "start" }}
              items={ER_RELATION_PRESETS.map((preset) => (
                <MenuItem
                  key={preset.id}
                  suffixIcon={
                    relPreset.id === preset.id ? <CheckIcon /> : undefined
                  }
                  onClick={() => setRelPreset(preset)}
                >
                  {preset.label}
                </MenuItem>
              ))}
            >
              <Button
                block
                justifyContent="space-between"
                variant="plain"
                size="small"
                prefix={<ArrowLeftRightIcon />}
                suffix={<ChevronDownIcon />}
              >
                {relPreset.label}
              </Button>
            </Menu>
            <Group gap="xs" wrap="nowrap">
              <MyoxusTextInput
                value={relLabel}
                onChange={setRelLabel}
                placeholder="has"
                data-testid="er-rel-label-input"
                onKeyDown={(event) => {
                  if (event.key === "Enter" && relFrom && relTo) {
                    controller.addRelationship({
                      from: relFrom,
                      to: relTo,
                      cardinalityA: relPreset.a,
                      cardinalityB: relPreset.b,
                      identification: relPreset.identification,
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
                data-testid="er-rel-add-confirm"
                onClick={() => {
                  controller.addRelationship({
                    from: relFrom,
                    to: relTo,
                    cardinalityA: relPreset.a,
                    cardinalityB: relPreset.b,
                    identification: relPreset.identification,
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

      <Button
        variant="plain"
        size="default"
        prefix={<GroupIcon />}
        data-testid="er-ribbon-add-group"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.addSubgraph();
        }}
      >
        {t["com.myoxus.keyboardShortcuts.group"]()}
      </Button>

      <Divider orientation="vertical" />

      <Menu
        contentOptions={{ align: "start" }}
        items={ER_DIRECTIONS.map((dir) => (
          <MenuItem
            key={dir}
            suffixIcon={state.direction === dir ? <CheckIcon /> : undefined}
            data-testid={`er-direction-${dir}`}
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
          data-testid="er-ribbon-direction"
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
        data-testid="er-ribbon-auto-layout"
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
          data-testid="er-ribbon-edit-label"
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
            data-testid="er-label-input"
            onKeyDown={(event) => {
              if (event.key === "Enter" && labelDraft.trim()) {
                onApply(labelDraft.trim());
                setLabelOpen(false);
              }
            }}
          />
          <Button
            variant="primary"
            size="small"
            disabled={!labelDraft.trim()}
            data-testid="er-label-apply"
            onClick={() => {
              onApply(labelDraft.trim());
              setLabelOpen(false);
            }}
          >
            {t["com.myoxus.editor.mermaid.architecture-apply"]()}
          </Button>
        </Group>
      </PopoverContent>
    </Popover>
  );

  const secondaryTools = state.selectedEntity ? (
    <>
      {renderLabelPopover(
        state.selectedEntity.label,
        (next) => controller.editSelectedEntity({ label: next }),
        t["com.myoxus.editor.mermaid.er-entity"](),
      )}
      <Button
        variant="plain"
        size="small"
        prefix={<PlusIcon />}
        data-testid="er-ribbon-quick-attribute"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          closePopovers();
          setAttrName("");
          setAttrType("string");
          setAttrKeys([]);
          setAttrOpen(true);
        }}
      >
        {t["com.myoxus.editor.mermaid.er-add-attribute"]()}
      </Button>
      {state.subgraphs.length > 0 && (
        <Menu
          contentOptions={{ align: "start" }}
          items={
            <>
              <MenuItem
                suffixIcon={
                  !state.selectedEntity.subgraphId ? <CheckIcon /> : undefined
                }
                onClick={() => controller.assignSelectedEntitySubgraph(null)}
              >
                {t["com.myoxus.editor.mermaid.option-default"]()}
              </MenuItem>
              {state.subgraphs.map((sg) => (
                <MenuItem
                  key={sg.id}
                  suffixIcon={
                    state.selectedEntity?.subgraphId === sg.id ? (
                      <CheckIcon />
                    ) : undefined
                  }
                  onClick={() => controller.assignSelectedEntitySubgraph(sg.id)}
                >
                  {sg.label}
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
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="er-ribbon-delete"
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
      {renderLabelPopover(
        state.selectedRelationship.label,
        (next) => controller.editSelectedRelationship({ label: next }),
        t["com.myoxus.editor.mermaid.er-relationship"](),
      )}
      <Menu
        contentOptions={{ align: "start" }}
        items={ER_CARDINALITIES.map((c) => (
          <MenuItem
            key={`a-${c.value}`}
            suffixIcon={
              state.selectedRelationship?.cardinalityA === c.value ? (
                <CheckIcon />
              ) : undefined
            }
            onClick={() =>
              controller.editSelectedRelationship({ cardinalityA: c.value })
            }
          >
            {`${c.symbol} · ${t[c.labelKey]()}`}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          suffix={<ChevronDownIcon />}
          data-testid="er-ribbon-card-a"
          onMouseDown={keepEditorFocus}
        >
          {ER_CARDINALITIES.find(
            (c) => c.value === state.selectedRelationship?.cardinalityA,
          )?.symbol ?? "1"}
        </Button>
      </Menu>

      <ToolbarQuickGroup>
        <Button
          variant={
            state.selectedRelationship.identification === "--"
              ? "secondary"
              : "plain"
          }
          size="small"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            controller.editSelectedRelationship({ identification: "--" });
          }}
        >
          {t["com.myoxus.editor.mermaid.option-solid"]()}
        </Button>
        <Button
          variant={
            state.selectedRelationship.identification === ".."
              ? "secondary"
              : "plain"
          }
          size="small"
          onMouseDown={keepEditorFocus}
          onClick={(event) => {
            blurTarget(event);
            controller.editSelectedRelationship({ identification: ".." });
          }}
        >
          {t["com.myoxus.editor.mermaid.option-dotted"]()}
        </Button>
      </ToolbarQuickGroup>

      <Menu
        contentOptions={{ align: "start" }}
        items={ER_CARDINALITIES.map((c) => (
          <MenuItem
            key={`b-${c.value}`}
            suffixIcon={
              state.selectedRelationship?.cardinalityB === c.value ? (
                <CheckIcon />
              ) : undefined
            }
            onClick={() =>
              controller.editSelectedRelationship({ cardinalityB: c.value })
            }
          >
            {`${c.symbol} · ${t[c.labelKey]()}`}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          suffix={<ChevronDownIcon />}
          data-testid="er-ribbon-card-b"
          onMouseDown={keepEditorFocus}
        >
          {ER_CARDINALITIES.find(
            (c) => c.value === state.selectedRelationship?.cardinalityB,
          )?.symbol ?? "N"}
        </Button>
      </Menu>

      <IconButton
        variant="plain"
        size="small"
        aria-label={t["com.myoxus.editor.mermaid.er-reverse"]()}
        tooltip={t["com.myoxus.editor.mermaid.er-reverse"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="er-ribbon-reverse"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.reverseSelectedRelationship();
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
        data-testid="er-ribbon-delete"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          controller.deleteSelection();
        }}
      >
        <DeleteIcon />
      </IconButton>
    </>
  ) : state.selectedSubgraph ? (
    <>
      {renderLabelPopover(
        state.selectedSubgraph.label,
        (next) => controller.renameSelectedSubgraph(next),
        t["com.myoxus.editor.mermaid.er-subgraph"](),
      )}
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="er-ribbon-delete"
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
      <Button variant="plain" size="small" disabled prefix={<TableIcon />}>
        {t["com.myoxus.editor.mermaid.er-entity"]()}
      </Button>
      <Button variant="plain" size="small" disabled prefix={<KeyRoundIcon />}>
        {t["com.myoxus.diagram.studio.er.attributes"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectionKind === "none"}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="er-ribbon-delete"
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
      ariaLabel={t["com.myoxus.diagram.studio.er.label"]()}
      toolbarTestId="er-studio-toolbar"
      testIdPrefix="er"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="erDiagram"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() =>
        controller.exportMmd(docTitle || "Entity Relationship")
      }
      onExportSvg={() =>
        void controller.exportSvg(docTitle || "Entity Relationship")
      }
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={state.selectionKind === "none" && state.nodeCount === 0}
      blankHint={t["com.myoxus.diagram.studio.er.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
