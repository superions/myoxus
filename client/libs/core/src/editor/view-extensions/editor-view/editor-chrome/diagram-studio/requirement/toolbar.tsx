// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { Doc } from "@myoxus/core/modules/doc";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowRightBigIcon,
  CheckIcon,
  ChevronDownIcon,
  ClipboardCheckIcon,
  ClipboardListIcon,
  CubePanelIcon,
  DeleteIcon,
  EditIcon,
  LayoutIcon,
  LinkIcon,
  Settings2Icon,
  ShieldAlertIcon,
  ShieldCheckIcon,
  ShieldIcon,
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
  REQUIREMENT_RELATIONS,
  REQUIREMENT_RISKS,
  REQUIREMENT_TYPES,
  REQUIREMENT_VERIFICATION_METHODS,
  type RequirementObjectKind,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import {
  blurTarget,
  DiagramStudioGalleryGrid,
  DiagramStudioShell,
  keepEditorFocus,
  type DiagramStudioGalleryItem,
} from "../shell";
import {
  RequirementStudioController,
  type RequirementDirection,
  type RequirementRelationKind,
} from "./controller";
import { DIAGRAM_LABEL_MAW, DIAGRAM_POPOVER_WIDTH } from "../popover-widths";

export interface RequirementStudioToolbarProps {
  readonly editor: EditorHost | null;
  readonly doc: Doc;
  readonly readonly?: boolean;
}

const REQUIREMENT_TYPE_LABELS: Record<
  (typeof REQUIREMENT_TYPES)[number],
  string
> = {
  requirement: "Requirement",
  functionalRequirement: "Functional",
  interfaceRequirement: "Interface",
  performanceRequirement: "Performance",
  physicalRequirement: "Physical",
  designConstraint: "Design constraint",
};

const RELATION_LABELS: Record<RequirementRelationKind, string> = {
  satisfies: "satisfies",
  verifies: "verifies",
  refines: "refines",
  traces: "traces",
  contains: "contains",
  copies: "copies",
  derives: "derives",
};

const DIRECTIONS: readonly {
  readonly id: RequirementDirection;
  readonly label: string;
}[] = [
  { id: "TB", label: "TB" },
  { id: "LR", label: "LR" },
  { id: "BT", label: "BT" },
  { id: "RL", label: "RL" },
];

export function RequirementStudioToolbar({
  editor,
  doc,
  readonly = false,
}: RequirementStudioToolbarProps) {
  const t = useI18n();
  const docTitle = useLiveData(doc.title$);
  const controller = useMemo(
    () => new RequirementStudioController(editor),
    [editor],
  );
  useEffect(() => () => controller.dispose(), [controller]);
  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );
  const effectiveReadonly = Boolean(
    readonly || !editor || editor.store.readonly,
  );

  const [reqGalleryOpen, setReqGalleryOpen] = useState(false);
  const [relOpen, setRelOpen] = useState(false);
  const [relFromKey, setRelFromKey] = useState("");
  const [relToKey, setRelToKey] = useState("");
  const [relKind, setRelKind] = useState<RequirementRelationKind>("satisfies");

  const [renameOpen, setRenameOpen] = useState(false);
  const [renameDraft, setRenameDraft] = useState("");

  const [propsOpen, setPropsOpen] = useState(false);
  const [reqIdDraft, setReqIdDraft] = useState("");
  const [reqTextDraft, setReqTextDraft] = useState("");
  const [reqRiskDraft, setReqRiskDraft] = useState("");
  const [reqVerifyDraft, setReqVerifyDraft] = useState("");
  const [elTypeDraft, setElTypeDraft] = useState("");
  const [elDocRefDraft, setElDocRefDraft] = useState("");
  const [sourceOpen, setSourceOpen] = useState(false);

  const selectionIdentity =
    state.selectedRequirement?.sourceKey ??
    state.selectedElement?.sourceKey ??
    state.selectedRelation?.sourceKey ??
    `count:${state.selectedCount}`;

  useEffect(() => {
    setRenameOpen(false);
    setPropsOpen(false);
  }, [selectionIdentity]);

  const closePopovers = () => {
    setReqGalleryOpen(false);
    setRelOpen(false);
    setRenameOpen(false);
    setPropsOpen(false);
    setSourceOpen(false);
  };

  const openRelationBuilder = () => {
    const selectedKey =
      state.selectedElement?.sourceKey ??
      state.selectedRequirement?.sourceKey ??
      state.objects[0]?.sourceKey ??
      "";
    const otherKey =
      state.objects.find((obj) => obj.sourceKey !== selectedKey)?.sourceKey ??
      selectedKey;
    setRelFromKey(selectedKey);
    setRelToKey(otherKey);
    setRelKind("satisfies");
    setRelOpen(true);
  };

  const requirementGalleryItems: readonly DiagramStudioGalleryItem[] =
    REQUIREMENT_TYPES.map((type) => ({
      id: type,
      label: REQUIREMENT_TYPE_LABELS[type],
      icon:
        type === "designConstraint" ? (
          <ShieldAlertIcon />
        ) : type === "performanceRequirement" ? (
          <ShieldCheckIcon />
        ) : (
          <ClipboardCheckIcon />
        ),
    }));

  const canConnect = state.objects.length >= 2;

  const primaryTools = (
    <>
      <Popover
        opened={reqGalleryOpen}
        onChange={setReqGalleryOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={reqGalleryOpen ? "secondary" : "plain"}
            size="default"
            prefix={<ClipboardListIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="requirement-ribbon-add-req"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !reqGalleryOpen;
              closePopovers();
              setReqGalleryOpen(next);
            }}
          >
            {t["com.myoxus.diagram.studio.requirement.requirements"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <DiagramStudioGalleryGrid
            title={t["com.myoxus.diagram.studio.requirement.requirements"]()}
            items={requirementGalleryItems}
            testIdPrefix="requirement-type-gallery"
            onPick={(id) => {
              controller.addObject(id as RequirementObjectKind);
              setReqGalleryOpen(false);
            }}
          />
        </PopoverContent>
      </Popover>

      <Button
        variant="plain"
        size="default"
        prefix={<CubePanelIcon />}
        data-testid="requirement-ribbon-add-element"
        onMouseDown={keepEditorFocus}
        onClick={(event) => {
          blurTarget(event);
          closePopovers();
          controller.addObject("element");
        }}
      >
        {t["com.myoxus.diagram.studio.requirement.element"]()}
      </Button>

      <Divider orientation="vertical" />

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
            prefix={<LinkIcon />}
            suffix={<ChevronDownIcon />}
            disabled={!canConnect}
            data-testid="requirement-ribbon-relation"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !relOpen;
              closePopovers();
              if (next) openRelationBuilder();
            }}
          >
            {t["com.myoxus.diagram.studio.class.relations"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.lgPlus}
            data-testid="requirement-relation-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.diagram.studio.class.relations"]()}
            </MyoxusText>
            <Group gap="xs" wrap="nowrap">
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={state.objects.map((obj) => (
                  <MenuItem
                    key={`from-${obj.sourceKey}`}
                    suffixIcon={
                      relFromKey === obj.sourceKey ? <CheckIcon /> : undefined
                    }
                    onClick={() => setRelFromKey(obj.sourceKey)}
                  >
                    {obj.name}
                  </MenuItem>
                ))}
              >
                <Button
                  variant="secondary"
                  size="small"
                  suffix={<ChevronDownIcon />}
                  data-testid="requirement-rel-from"
                >
                  <MyoxusText
                    component="span"
                    truncate
                    maw={DIAGRAM_LABEL_MAW.compact}
                  >
                    {state.objects.find((o) => o.sourceKey === relFromKey)
                      ?.name ?? relFromKey}
                  </MyoxusText>
                </Button>
              </Menu>
              <ArrowRightBigIcon />
              <Menu
                noPortal
                contentOptions={{ align: "start" }}
                items={state.objects.map((obj) => (
                  <MenuItem
                    key={`to-${obj.sourceKey}`}
                    suffixIcon={
                      relToKey === obj.sourceKey ? <CheckIcon /> : undefined
                    }
                    onClick={() => setRelToKey(obj.sourceKey)}
                  >
                    {obj.name}
                  </MenuItem>
                ))}
              >
                <Button
                  variant="secondary"
                  size="small"
                  suffix={<ChevronDownIcon />}
                  data-testid="requirement-rel-to"
                >
                  <MyoxusText
                    component="span"
                    truncate
                    maw={DIAGRAM_LABEL_MAW.compact}
                  >
                    {state.objects.find((o) => o.sourceKey === relToKey)
                      ?.name ?? relToKey}
                  </MyoxusText>
                </Button>
              </Menu>
            </Group>
            <Menu
              noPortal
              contentOptions={{ align: "start" }}
              items={REQUIREMENT_RELATIONS.map((kind) => (
                <MenuItem
                  key={kind}
                  data-testid={`requirement-rel-kind-${kind}`}
                  suffixIcon={relKind === kind ? <CheckIcon /> : undefined}
                  onClick={() => setRelKind(kind)}
                >
                  {RELATION_LABELS[kind]}
                </MenuItem>
              ))}
            >
              <Button
                block
                justifyContent="space-between"
                variant="plain"
                size="small"
                prefix={<LinkIcon />}
                suffix={<ChevronDownIcon />}
                data-testid="requirement-rel-kind-trigger"
              >
                {RELATION_LABELS[relKind]}
              </Button>
            </Menu>
            <Group justify="flex-end">
              <Button
                variant="primary"
                size="small"
                disabled={!relFromKey || !relToKey}
                data-testid="requirement-rel-apply"
                onClick={() => {
                  if (!relFromKey || !relToKey) return;
                  controller.addRelation(relFromKey, relToKey, relKind);
                  setRelOpen(false);
                }}
              >
                {t["com.myoxus.editor.mermaid.architecture-apply"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

      <Divider orientation="vertical" />

      <Menu
        contentOptions={{ align: "start" }}
        items={DIRECTIONS.map((dir) => (
          <MenuItem
            key={dir.id}
            data-testid={`requirement-direction-${dir.id}`}
            suffixIcon={state.direction === dir.id ? <CheckIcon /> : undefined}
            onClick={() => controller.setDirection(dir.id)}
          >
            {dir.label}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="default"
          suffix={<ChevronDownIcon />}
          data-testid="requirement-ribbon-direction"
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
        data-testid="requirement-ribbon-auto-layout"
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

  const selectedObj = state.selectedRequirement ?? state.selectedElement;

  const secondaryTools = selectedObj ? (
    <>
      <Popover
        opened={renameOpen}
        onChange={setRenameOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={renameOpen ? "secondary" : "plain"}
            size="small"
            prefix={<EditIcon />}
            data-testid="requirement-ribbon-rename"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !renameOpen;
              closePopovers();
              if (next) {
                setRenameDraft(selectedObj.name);
                setRenameOpen(true);
              }
            }}
          >
            <MyoxusText component="span" truncate maw={DIAGRAM_LABEL_MAW.lg}>
              {selectedObj.name}
            </MyoxusText>
          </Button>
        </PopoverTarget>
        <PopoverContent>
          <Stack
            gap="xs"
            w={DIAGRAM_POPOVER_WIDTH.compact}
            data-testid="requirement-rename-popover"
          >
            <MyoxusText tone="secondary" typographySlot="caption">
              {t["Rename"]()}
            </MyoxusText>
            <MyoxusTextInput
              value={renameDraft}
              onChange={setRenameDraft}
              data-testid="requirement-rename-input"
              onKeyDown={(event) => {
                if (event.key === "Enter" && renameDraft.trim()) {
                  controller.renameSelectedObject(renameDraft);
                  setRenameOpen(false);
                }
              }}
            />
            <Group justify="flex-end">
              <Button
                variant="primary"
                size="small"
                disabled={!renameDraft.trim()}
                data-testid="requirement-rename-apply"
                onClick={() => {
                  controller.renameSelectedObject(renameDraft);
                  setRenameOpen(false);
                }}
              >
                {t["com.myoxus.editor.mermaid.architecture-apply"]()}
              </Button>
            </Group>
          </Stack>
        </PopoverContent>
      </Popover>

      {state.selectedRequirement && (
        <Menu
          contentOptions={{ align: "start" }}
          items={REQUIREMENT_TYPES.map((type) => (
            <MenuItem
              key={type}
              data-testid={`requirement-change-type-${type}`}
              suffixIcon={
                state.selectedRequirement?.requirementType === type ? (
                  <CheckIcon />
                ) : undefined
              }
              onClick={() =>
                controller.updateSelectedRequirement({ requirementType: type })
              }
            >
              {REQUIREMENT_TYPE_LABELS[type]}
            </MenuItem>
          ))}
        >
          <Button
            variant="plain"
            size="small"
            prefix={<ClipboardCheckIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="requirement-ribbon-type"
            onMouseDown={keepEditorFocus}
          >
            {REQUIREMENT_TYPE_LABELS[
              state.selectedRequirement
                .requirementType as (typeof REQUIREMENT_TYPES)[number]
            ] ?? state.selectedRequirement.requirementType}
          </Button>
        </Menu>
      )}

      {state.selectedRequirement && (
        <Menu
          contentOptions={{ align: "start" }}
          items={REQUIREMENT_RISKS.map((risk) => (
            <MenuItem
              key={risk}
              data-testid={`requirement-risk-${risk}`}
              suffixIcon={
                state.selectedRequirement?.risk === risk ? (
                  <CheckIcon />
                ) : undefined
              }
              onClick={() => controller.updateSelectedRequirement({ risk })}
            >
              {risk}
            </MenuItem>
          ))}
        >
          <Button
            variant="plain"
            size="small"
            prefix={<ShieldIcon />}
            suffix={<ChevronDownIcon />}
            data-testid="requirement-ribbon-risk"
            onMouseDown={keepEditorFocus}
          >
            {state.selectedRequirement.risk ||
              t["com.myoxus.editor.mermaid.selected-requirement-risk"]()}
          </Button>
        </Menu>
      )}

      <Popover
        opened={propsOpen}
        onChange={setPropsOpen}
        position="bottom-start"
        fitViewport
      >
        <PopoverTarget>
          <Button
            variant={propsOpen ? "secondary" : "plain"}
            size="small"
            prefix={<Settings2Icon />}
            suffix={<ChevronDownIcon />}
            data-testid="requirement-ribbon-properties"
            onMouseDown={keepEditorFocus}
            onClick={(event) => {
              blurTarget(event);
              const next = !propsOpen;
              closePopovers();
              if (next) {
                if (state.selectedRequirement) {
                  setReqIdDraft(state.selectedRequirement.requirementId);
                  setReqTextDraft(state.selectedRequirement.text);
                  setReqRiskDraft(state.selectedRequirement.risk);
                  setReqVerifyDraft(state.selectedRequirement.verifyMethod);
                } else if (state.selectedElement) {
                  setElTypeDraft(state.selectedElement.elementType);
                  setElDocRefDraft(state.selectedElement.docRef);
                }
                setPropsOpen(true);
              }
            }}
          >
            {t["com.myoxus.diagram.studio.requirement.properties"]()}
          </Button>
        </PopoverTarget>
        <PopoverContent>
          {state.selectedRequirement
            ? (() => {
                const submitRequirementProps = () => {
                  controller.updateSelectedRequirement({
                    requirementId: reqIdDraft,
                    text: reqTextDraft,
                    risk: reqRiskDraft,
                    verifyMethod: reqVerifyDraft,
                  });
                  setPropsOpen(false);
                };
                return (
                  <Stack
                    gap="xs"
                    w={DIAGRAM_POPOVER_WIDTH.standard}
                    data-testid="requirement-props-popover"
                  >
                    <MyoxusText tone="secondary" typographySlot="caption">
                      {t["com.myoxus.diagram.studio.requirement.properties"]()}
                    </MyoxusText>
                    <MyoxusTextInput
                      value={reqIdDraft}
                      onChange={setReqIdDraft}
                      placeholder={t[
                        "com.myoxus.editor.mermaid.selected-requirement-id"
                      ]()}
                      data-testid="requirement-prop-id"
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          submitRequirementProps();
                        }
                      }}
                    />
                    <MyoxusTextInput
                      value={reqTextDraft}
                      onChange={setReqTextDraft}
                      placeholder={t[
                        "com.myoxus.editor.mermaid.selected-requirement-text"
                      ]()}
                      data-testid="requirement-prop-text"
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          submitRequirementProps();
                        }
                      }}
                    />
                    <Group gap="xs" grow>
                      <Menu
                        noPortal
                        contentOptions={{ align: "start" }}
                        items={[
                          <MenuItem
                            key="none"
                            suffixIcon={
                              !reqRiskDraft ? <CheckIcon /> : undefined
                            }
                            onClick={() => setReqRiskDraft("")}
                          >
                            —
                          </MenuItem>,
                          ...REQUIREMENT_RISKS.map((risk) => (
                            <MenuItem
                              key={risk}
                              suffixIcon={
                                reqRiskDraft === risk ? (
                                  <CheckIcon />
                                ) : undefined
                              }
                              onClick={() => setReqRiskDraft(risk)}
                            >
                              {risk}
                            </MenuItem>
                          )),
                        ]}
                      >
                        <Button
                          variant="secondary"
                          size="small"
                          suffix={<ChevronDownIcon />}
                          data-testid="requirement-prop-risk"
                        >
                          {reqRiskDraft || "Risk"}
                        </Button>
                      </Menu>
                      <Menu
                        noPortal
                        contentOptions={{ align: "start" }}
                        items={[
                          <MenuItem
                            key="none"
                            suffixIcon={
                              !reqVerifyDraft ? <CheckIcon /> : undefined
                            }
                            onClick={() => setReqVerifyDraft("")}
                          >
                            —
                          </MenuItem>,
                          ...REQUIREMENT_VERIFICATION_METHODS.map((method) => (
                            <MenuItem
                              key={method}
                              suffixIcon={
                                reqVerifyDraft === method ? (
                                  <CheckIcon />
                                ) : undefined
                              }
                              onClick={() => setReqVerifyDraft(method)}
                            >
                              {method}
                            </MenuItem>
                          )),
                        ]}
                      >
                        <Button
                          variant="secondary"
                          size="small"
                          suffix={<ChevronDownIcon />}
                          data-testid="requirement-prop-verify"
                        >
                          {reqVerifyDraft || "Verify"}
                        </Button>
                      </Menu>
                    </Group>
                    <Group justify="flex-end">
                      <Button
                        variant="primary"
                        size="small"
                        data-testid="requirement-props-apply"
                        onClick={submitRequirementProps}
                      >
                        {t["com.myoxus.editor.mermaid.architecture-apply"]()}
                      </Button>
                    </Group>
                  </Stack>
                );
              })()
            : (() => {
                const submitElementProps = () => {
                  controller.updateSelectedElement({
                    elementType: elTypeDraft,
                    docRef: elDocRefDraft,
                  });
                  setPropsOpen(false);
                };
                return (
                  <Stack
                    gap="xs"
                    w={DIAGRAM_POPOVER_WIDTH.md}
                    data-testid="requirement-props-popover"
                  >
                    <MyoxusText tone="secondary" typographySlot="caption">
                      {t["com.myoxus.diagram.studio.requirement.properties"]()}
                    </MyoxusText>
                    <MyoxusTextInput
                      value={elTypeDraft}
                      onChange={setElTypeDraft}
                      placeholder={t[
                        "com.myoxus.editor.mermaid.selected-requirement-element-type"
                      ]()}
                      data-testid="requirement-el-type"
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          submitElementProps();
                        }
                      }}
                    />
                    <MyoxusTextInput
                      value={elDocRefDraft}
                      onChange={setElDocRefDraft}
                      placeholder={t[
                        "com.myoxus.editor.mermaid.selected-requirement-doc-ref"
                      ]()}
                      data-testid="requirement-el-docref"
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          submitElementProps();
                        }
                      }}
                    />
                    <Group justify="flex-end">
                      <Button
                        variant="primary"
                        size="small"
                        data-testid="requirement-props-apply"
                        onClick={submitElementProps}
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
        data-testid="requirement-ribbon-delete"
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
      <Menu
        contentOptions={{ align: "start" }}
        items={REQUIREMENT_RELATIONS.map((kind) => (
          <MenuItem
            key={kind}
            data-testid={`requirement-edge-kind-${kind}`}
            suffixIcon={
              state.selectedRelation?.kind === kind ? <CheckIcon /> : undefined
            }
            onClick={() => controller.updateSelectedRelationKind(kind)}
          >
            {RELATION_LABELS[kind]}
          </MenuItem>
        ))}
      >
        <Button
          variant="plain"
          size="small"
          prefix={<LinkIcon />}
          suffix={<ChevronDownIcon />}
          data-testid="requirement-ribbon-edge-kind"
          onMouseDown={keepEditorFocus}
        >
          {state.selectedRelation.kind}
        </Button>
      </Menu>
      <IconButton
        variant="plain"
        size="small"
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="requirement-ribbon-delete"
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
        prefix={<ClipboardCheckIcon />}
      >
        {t["com.myoxus.diagram.studio.requirement.requirements"]()}
      </Button>
      <Button variant="plain" size="small" disabled prefix={<Settings2Icon />}>
        {t["com.myoxus.diagram.studio.requirement.properties"]()}
      </Button>
      <IconButton
        variant="plain"
        size="small"
        disabled={state.selectedCount === 0}
        aria-label={t["Delete"]()}
        tooltip={t["Delete"]()}
        tooltipOptions={{ side: "bottom" }}
        data-testid="requirement-ribbon-delete"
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
      ariaLabel={t["com.myoxus.diagram.studio.requirement.label"]()}
      toolbarTestId="requirement-studio-toolbar"
      testIdPrefix="requirement"
      readonly={effectiveReadonly}
      canUndo={state.canUndo}
      canRedo={state.canRedo}
      onUndo={() => controller.undo()}
      onRedo={() => controller.redo()}
      source={state.source}
      onApplySource={(nextSource) => controller.applySource(nextSource)}
      diagramType="requirementDiagram"
      onLoadTemplate={(source) => controller.loadExampleTemplate(source)}
      onExportMmd={() => controller.exportMmd(docTitle || "requirement")}
      onExportSvg={() => void controller.exportSvg(docTitle || "requirement")}
      onFit={() => controller.fitDiagram()}
      primaryTools={primaryTools}
      secondaryTools={secondaryTools}
      showBlankHint={state.objects.length === 0}
      blankHint={t["com.myoxus.diagram.studio.requirement.blank-hint"]()}
      onOpenSharedPopover={closePopovers}
      sourceOpen={sourceOpen}
      onSourceOpenChange={setSourceOpen}
    />
  );
}
