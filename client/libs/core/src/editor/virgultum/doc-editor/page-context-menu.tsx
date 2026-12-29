// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { useServiceOptional } from "@myoxus/infra";
import { notify, useClickOutside } from "@myoxus/ui-facade";
import type { SelectionAction } from "@virgultum/core/services";
import type { Store } from "@virgultum/core/store";
import { useCallback, useEffect, useMemo } from "react";
import { createPortal } from "react-dom";

import { DocCommentManagerService } from "../../../modules/comment/services/doc-comment-manager";
import { DocsService } from "../../../modules/doc";
import { ViewService, WorkbenchService } from "../../../modules/workbench";
import {
  AIProvider,
  COPILOT_ACTION_CATALOG,
  type CopilotActionGroup,
  type CopilotActionSpec,
  getCopilotActionLabel,
  getCopilotChoiceLabel,
  getCopilotGroupLabel,
} from "../../ai/engine";
import { EditorActionMenu } from "../../view-extensions/editor-view/editor-chrome/action-menu";
import type {
  PageBlockConversionTarget,
  PageInteraction,
} from "./page-interaction";

export interface PageContextMenuAnchor {
  x: number;
  y: number;
  blockId: string | null;
}

const PAGE_AI_GROUPS: ReadonlyArray<{
  group: CopilotActionGroup;
  id: string;
  icon: NonNullable<SelectionAction["icon"]>;
}> = [
  { group: "review", id: "page-ctx-ai-review", icon: "ExplainIcon" },
  { group: "edit", id: "page-ctx-ai-edit", icon: "ImproveWritingIcon" },
  { group: "draft", id: "page-ctx-ai-draft", icon: "PenIcon" },
];

const TEXT_COLOR_KEYS = {
  red: "com.myoxus.editor.table.color.red",
  orange: "com.myoxus.editor.table.color.orange",
  yellow: "com.myoxus.editor.table.color.yellow",
  green: "com.myoxus.editor.table.color.green",
  teal: "com.myoxus.editor.table.color.teal",
  blue: "com.myoxus.editor.table.color.blue",
  purple: "com.myoxus.editor.table.color.purple",
  grey: "com.myoxus.editor.table.color.grey",
} as const;

const TEXT_MARKER_KEYS = {
  yellow: "com.myoxus.editor.text-marker.yellow",
  green: "com.myoxus.editor.text-marker.green",
  pink: "com.myoxus.editor.text-marker.pink",
  orange: "com.myoxus.editor.text-marker.orange",
  blue: "com.myoxus.editor.text-marker.blue",
} as const;

/**
 * Right-click context menu for Page mode (`VirgultumPageEditor`).
 *
 * Combines general document/block actions (clipboard, conversions, formatting,
 * insert, comments, duplicate/delete) with structured, localized Myoxus AI
 * submenus backed by `EditorActionMenu` (`@myoxus/ui-facade`).
 */
export function PageContextMenu({
  page,
  controller,
  anchor,
  readonly,
  enableAI,
  canComment,
  dismiss,
  changed,
  onOpenLink,
  onOpenDocumentFields,
  onOpenBuildingBlock,
}: {
  page: Store;
  controller: PageInteraction;
  anchor: PageContextMenuAnchor;
  readonly: boolean;
  enableAI: boolean;
  canComment: boolean;
  dismiss: () => void;
  changed: () => void;
  onOpenLink: () => void;
  onOpenDocumentFields: () => void;
  onOpenBuildingBlock?: (blockId: string) => void;
}) {
  const t = useI18n();
  const docsService = useServiceOptional(DocsService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const view = useServiceOptional(ViewService)?.view;
  const docCommentManager = useServiceOptional(DocCommentManagerService);
  const close = useCallback(() => {
    dismiss();
    queueMicrotask(() => controller.restore());
  }, [controller, dismiss]);

  const handlePointerDownOutside = useCallback(
    (event: Event) => {
      if (
        event.target instanceof Element &&
        event.target.closest("[data-myoxus-ui-role='menu-sub-content']")
      ) {
        return;
      }
      close();
    },
    [close],
  );

  const menuRef = useClickOutside<HTMLElement>(
    handlePointerDownOutside,
    ["pointerdown"],
    undefined,
    true,
    true,
  );

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [close]);

  const actions = useMemo<SelectionAction[]>(() => {
    const isReadonly = readonly || page.readonly;
    const selectedText = controller.selectedText().trim();
    const hasTextSelection = selectedText.length > 0;
    const targetBlockId = anchor.blockId;
    const targetModel = targetBlockId ? page.getModelById(targetBlockId) : null;
    const hasTargetBlock = Boolean(
      targetModel && targetModel.flavour !== "myoxus:page",
    );
    const hasFixedTarget = Boolean(
      targetModel && page.hasFixedText(targetModel),
    );
    const blockText = targetModel?.text?.toString().trim() ?? "";
    const aiContextText = selectedText || blockText;
    const alignment = controller.alignment();
    const groups: SelectionAction[] = [];

    const runWithBlockContext = (fn: () => void) => {
      controller.ensureContextBlock(targetBlockId);
      fn();
    };

    // ── 1. Clipboard & selection ─────────────────────────────────────────────
    const clipboardItems: SelectionAction[] = [];
    if (
      !isReadonly &&
      (hasTextSelection || (hasTargetBlock && !hasFixedTarget))
    ) {
      clipboardItems.push({
        id: "page-ctx-cut",
        label: t["com.myoxus.context-menu.cut"](),
        icon: "ScissorsIcon",
        disabled: false,
        run: () => {
          dismiss();
          void controller
            .cutContext(targetBlockId)
            .then((ok) => {
              if (ok) changed();
            })
            .catch(console.error);
        },
      });
    }
    if (hasTextSelection || hasTargetBlock) {
      clipboardItems.push({
        id: "page-ctx-copy",
        label: t["Copy"](),
        icon: "CopyIcon",
        disabled: false,
        run: () => {
          dismiss();
          void controller
            .copyContext(targetBlockId)
            .then((ok) => {
              if (ok) notify({ title: t["Copied to clipboard"]() });
            })
            .catch(() => {
              notify({ title: t["com.myoxus.editor.clipboard.copy-failed"]() });
            });
        },
      });
      clipboardItems.push({
        id: "page-ctx-copy-markdown",
        label: t["com.myoxus.editor.copy-as-markdown"](),
        icon: "CopyIcon",
        disabled: false,
        run: () => {
          dismiss();
          void controller
            .copyContextAsMarkdown(targetBlockId)
            .then((ok) => {
              if (ok) {
                notify({
                  title: t["com.myoxus.editor.copy-as-markdown.copied"](),
                });
              }
            })
            .catch(() => {
              notify({ title: t["com.myoxus.editor.clipboard.copy-failed"]() });
            });
        },
      });
    }
    if (!isReadonly) {
      clipboardItems.push({
        id: "page-ctx-paste",
        label: t["com.myoxus.context-menu.paste"](),
        icon: "PasteIcon",
        disabled: false,
        run: () => {
          dismiss();
          if (
            typeof navigator === "undefined" ||
            typeof navigator.clipboard?.readText !== "function"
          ) {
            notify({
              title:
                t["com.myoxus.editor.context-menu.clipboard-read-blocked"](),
            });
            return;
          }
          void navigator.clipboard
            .readText()
            .then((text) => {
              if (!text) return;
              if (controller.pastePlainText(text, targetBlockId)) {
                changed();
              }
            })
            .catch(() => {
              notify({
                title:
                  t["com.myoxus.editor.context-menu.clipboard-read-blocked"](),
              });
            });
        },
      });
    }
    clipboardItems.push({
      id: "page-ctx-select-all",
      label: t["com.myoxus.keyboardShortcuts.selectAll"](),
      icon: "SelectionIcon",
      disabled: false,
      run: () => {
        dismiss();
        controller.selectAllBody();
        changed();
      },
    });
    groups.push({
      id: "page-ctx-group-clipboard",
      label: "",
      disabled: false,
      actions: clipboardItems,
    });

    // ── 2. Block conversions, formatting & insert ────────────────────────────
    if (!isReadonly && (hasTargetBlock || hasTextSelection)) {
      const editItems: SelectionAction[] = [];

      const convertItem = (
        target: PageBlockConversionTarget,
        label: string,
        icon: NonNullable<SelectionAction["icon"]>,
      ): SelectionAction => ({
        id: `page-ctx-convert-${target}`,
        label,
        icon,
        disabled: false,
        run: () => {
          runWithBlockContext(() => controller.convertSelectedBlocks(target));
          changed();
          close();
        },
      });

      if (hasTargetBlock && !hasFixedTarget) {
        editItems.push({
          id: "page-ctx-turn-into",
          label: t["com.myoxus.editor.keyboard.turn-into"](),
          icon: "TextIcon",
          disabled: false,
          control: {
            type: "menu",
            items: [
              convertItem("text", t["Text"](), "TextIcon"),
              convertItem("h1", t["Heading"]({ number: "1" }), "Heading1Icon"),
              convertItem("h2", t["Heading"]({ number: "2" }), "Heading2Icon"),
              convertItem("h3", t["Heading"]({ number: "3" }), "Heading3Icon"),
              convertItem(
                "bulleted",
                t["com.myoxus.editor.slash.bulleted-list"](),
                "BulletedListIcon",
              ),
              convertItem(
                "numbered",
                t["com.myoxus.editor.slash.numbered-list"](),
                "NumberedListIcon",
              ),
              convertItem(
                "todo",
                t["com.myoxus.editor.slash.todo-list"](),
                "CheckBoxCheckLinearIcon",
              ),
              convertItem(
                "quote",
                t["com.myoxus.editor.keyboard.quote"](),
                "QuoteIcon",
              ),
              convertItem(
                "code",
                t["com.myoxus.editor.slash.code-block"](),
                "CodeBlockIcon",
              ),
              convertItem(
                "callout",
                t["com.myoxus.editor.slash.callout"](),
                "FontIcon",
              ),
            ],
          },
        });
      }

      const formatSubGroups: SelectionAction[] = [];
      if (hasTextSelection) {
        const formatMark = (key: string, value?: string | null) => () => {
          controller.format(key, value);
          changed();
          close();
        };
        formatSubGroups.push({
          id: "page-ctx-format-inline",
          label: "",
          disabled: false,
          actions: [
            {
              id: "page-ctx-bold",
              label: t["Bold"](),
              icon: "BoldIcon",
              active: controller.markActive("bold"),
              disabled: false,
              run: formatMark("bold"),
            },
            {
              id: "page-ctx-italic",
              label: t["com.myoxus.keyboardShortcuts.italic"](),
              icon: "ItalicIcon",
              active: controller.markActive("italic"),
              disabled: false,
              run: formatMark("italic"),
            },
            {
              id: "page-ctx-underline",
              label: t["com.myoxus.keyboardShortcuts.underline"](),
              icon: "UnderLineIcon",
              active: controller.markActive("underline"),
              disabled: false,
              run: formatMark("underline"),
            },
            {
              id: "page-ctx-strike",
              label: t["com.myoxus.keyboardShortcuts.strikethrough"](),
              icon: "StrikeThroughIcon",
              active: controller.markActive("strike"),
              disabled: false,
              run: formatMark("strike"),
            },
            {
              id: "page-ctx-code",
              label: t["com.myoxus.editor.keyboard.code"](),
              icon: "CodeIcon",
              active: controller.markActive("code"),
              disabled: false,
              run: formatMark("code"),
            },
            {
              id: "page-ctx-link",
              label: t["com.myoxus.editor.keyboard.link"](),
              icon: "LinkIcon",
              disabled: false,
              run: () => {
                dismiss();
                onOpenLink();
              },
            },
          ],
        });
        formatSubGroups.push({
          id: "page-ctx-format-colors",
          label: "",
          disabled: false,
          actions: [
            {
              id: "page-ctx-text-color",
              label: t["com.myoxus.editor.toolbar.text-color"](),
              icon: "TextColorIcon",
              disabled: false,
              control: {
                type: "menu",
                items: [
                  {
                    id: "page-ctx-color-default",
                    icon: "ResetIcon",
                    label: t["com.myoxus.editor.keyboard.default-color"](),
                    disabled: false,
                    run: formatMark("color", null),
                  },
                  {
                    id: "page-ctx-color-regular",
                    label: t["com.myoxus.editor.toolbar.text-color"](),
                    disabled: false,
                    actions: (
                      [
                        "red",
                        "orange",
                        "yellow",
                        "green",
                        "teal",
                        "blue",
                        "purple",
                        "grey",
                      ] as const
                    ).map((name) => ({
                      id: `page-ctx-color-${name}`,
                      label: t[TEXT_COLOR_KEYS[name]](),
                      swatch: `var(--myoxus-text-highlight-foreground-${name})`,
                      disabled: false,
                      run: formatMark(
                        "color",
                        `var(--myoxus-text-highlight-foreground-${name})`,
                      ),
                    })),
                  },
                ],
              },
            },
            {
              id: "page-ctx-text-marker",
              label: t["com.myoxus.editor.toolbar.background-color"](),
              icon: "HighLightLinearIcon",
              disabled: false,
              control: {
                type: "menu",
                items: [
                  {
                    id: "page-ctx-marker-clear",
                    icon: "ResetIcon",
                    label: t["com.myoxus.editor.table.color.default"](),
                    disabled: false,
                    run: formatMark("background", null),
                  },
                  {
                    id: "page-ctx-bg-regular",
                    label: t["com.myoxus.editor.toolbar.background-color"](),
                    disabled: false,
                    actions: (
                      [
                        "red",
                        "orange",
                        "yellow",
                        "green",
                        "teal",
                        "blue",
                        "purple",
                        "grey",
                      ] as const
                    ).map((name) => {
                      const value =
                        name === "grey"
                          ? "var(--myoxus-tag-gray)"
                          : `var(--myoxus-text-highlight-${name})`;
                      return {
                        id: `page-ctx-bg-${name}`,
                        label: t[TEXT_COLOR_KEYS[name]](),
                        swatch: value,
                        disabled: false,
                        run: formatMark("background", value),
                      };
                    }),
                  },
                  {
                    id: "page-ctx-bg-marker",
                    label: t["com.myoxus.editor.toolbar.text-marker"](),
                    disabled: false,
                    actions: (
                      ["yellow", "green", "pink", "orange", "blue"] as const
                    ).map((name) => ({
                      id: `page-ctx-marker-${name}`,
                      label: t[TEXT_MARKER_KEYS[name]](),
                      swatch: `var(--myoxus-sem-text-marker-${name})`,
                      disabled: false,
                      run: formatMark(
                        "background",
                        `var(--myoxus-sem-text-marker-${name})`,
                      ),
                    })),
                  },
                ],
              },
            },
          ],
        });
      }

      if (alignment || hasTargetBlock) {
        formatSubGroups.push({
          id: "page-ctx-format-align",
          label: "",
          disabled: false,
          actions: [
            {
              id: "page-ctx-align-left",
              label: t["com.myoxus.editor.toolbar.align-left"](),
              icon: "TextAlignLeftIcon",
              active: alignment === "left",
              disabled: false,
              run: () => {
                runWithBlockContext(() => controller.align("left"));
                changed();
                close();
              },
            },
            {
              id: "page-ctx-align-center",
              label: t["com.myoxus.editor.toolbar.align-center"](),
              icon: "TextAlignCenterIcon",
              active: alignment === "center",
              disabled: false,
              run: () => {
                runWithBlockContext(() => controller.align("center"));
                changed();
                close();
              },
            },
            {
              id: "page-ctx-align-right",
              label: t["com.myoxus.editor.toolbar.align-right"](),
              icon: "TextAlignRightIcon",
              active: alignment === "right",
              disabled: false,
              run: () => {
                runWithBlockContext(() => controller.align("right"));
                changed();
                close();
              },
            },
          ],
        });
      }

      if (formatSubGroups.length > 0) {
        editItems.push({
          id: "page-ctx-format",
          label: t["com.myoxus.editor.context-menu.format"](),
          icon: "EditIcon",
          disabled: false,
          control: {
            type: "menu",
            items: formatSubGroups,
          },
        });
      }

      const insertItems: SelectionAction[] = [
        {
          id: "page-ctx-insert-fields",
          label: t["com.myoxus.editor.field.document-fields"](),
          icon: "InsertIntoPageIcon",
          disabled: false,
          run: () => {
            controller.ensureContextBlock(targetBlockId);
            dismiss();
            onOpenDocumentFields();
          },
        },
      ];
      if (onOpenBuildingBlock && targetBlockId && hasTargetBlock) {
        insertItems.push({
          id: "page-ctx-insert-building-block",
          label: t["com.myoxus.templates.blocks.insert"](),
          icon: "TemplateIcon",
          disabled: false,
          run: () => {
            dismiss();
            onOpenBuildingBlock(targetBlockId);
          },
        });
      }
      if (hasTextSelection && docsService) {
        insertItems.push({
          id: "page-ctx-linked-doc",
          label: t["com.myoxus.editor.toolbar.create-linked-doc"](),
          icon: "LinkedPageIcon",
          disabled: false,
          run: () => {
            const title = selectedText.slice(0, 120);
            const created = docsService.createDoc({ title });
            controller.replaceSelectionWithLinkedDoc(created.id);
            changed();
            dismiss();
          },
        });
      }
      editItems.push({
        id: "page-ctx-insert",
        label: t["com.myoxus.editor.context-menu.insert-content"](),
        icon: "PlusIcon",
        disabled: false,
        control: {
          type: "menu",
          items: insertItems,
        },
      });

      if (editItems.length > 0) {
        groups.push({
          id: "page-ctx-group-edit",
          label: "",
          disabled: false,
          actions: editItems,
        });
      }
    }

    // ── 3. Collaboration (Comments) ──────────────────────────────────────────
    if (!isReadonly && canComment && docCommentManager && hasTextSelection) {
      groups.push({
        id: "page-ctx-group-collab",
        label: "",
        disabled: false,
        actions: [
          {
            id: "page-ctx-comment",
            label: t["com.myoxus.editor.toolbar.comment"](),
            icon: "CommentIcon",
            disabled: false,
            run: () => {
              const selection = controller.selectedTextSelection();
              if (!selection) return;
              const preview = selectedText.slice(0, 200);
              workbench?.activeView$.value?.showTool("comment");
              const ref = docCommentManager.get(page);
              void ref.obj
                .addComment(
                  [selection],
                  preview || t["com.myoxus.editor.toolbar.comment"](),
                )
                .finally(() => ref.release());
              dismiss();
            },
          },
        ],
      });
    }

    // ── 4. Myoxus AI (compact, structured submenus for Page mode) ────────────
    if (enableAI && !isReadonly) {
      const sendToChat = (promptInput: string) => {
        dismiss();
        view?.showTool("chat");
        AIProvider.slots.requestSendWithChat.next({
          host: null,
          docId: page.id,
          input: promptInput,
          ...(aiContextText
            ? { context: { quote: aiContextText, markdown: aiContextText } }
            : {}),
        });
      };

      const specToPageAIAction = (spec: CopilotActionSpec): SelectionAction => {
        const actionLabel = getCopilotActionLabel(spec, t);
        if (spec.subChoices?.length) {
          return {
            id: `page-ctx-ai-${spec.id}`,
            label: actionLabel,
            icon: spec.icon,
            disabled: false,
            control: {
              type: "menu",
              items: spec.subChoices.map((choice) => {
                const choiceLabel = getCopilotChoiceLabel(choice, t);
                return {
                  id: `page-ctx-ai-${choice.testId ?? choice.key}`,
                  label: choiceLabel,
                  disabled: false,
                  run: () => sendToChat(`${actionLabel}: ${choiceLabel}`),
                };
              }),
            },
          };
        }
        return {
          id: `page-ctx-ai-${spec.id}`,
          label: actionLabel,
          icon: spec.icon,
          disabled: false,
          run: () => sendToChat(actionLabel),
        };
      };

      const aiItems: SelectionAction[] = [
        {
          id: "page-ctx-ai-ask",
          label: t["com.myoxus.editor.toolbar.ask-ai"](),
          icon: "AiIcon",
          disabled: false,
          run: () => {
            dismiss();
            view?.showTool("chat");
            AIProvider.slots.requestOpenWithChat.next({
              host: null,
              docId: page.id,
              mode: "page",
              autoSelect: !aiContextText,
              ...(aiContextText
                ? {
                    context: { quote: aiContextText, markdown: aiContextText },
                  }
                : {}),
            });
          },
        },
      ];

      for (const { group, id, icon } of PAGE_AI_GROUPS) {
        const specs = COPILOT_ACTION_CATALOG.filter(
          (spec) => spec.group === group && spec.scopes.includes("note"),
        );
        if (!specs.length) continue;
        aiItems.push({
          id,
          label: getCopilotGroupLabel(group, t),
          icon,
          disabled: false,
          control: {
            type: "menu",
            items: specs.map(specToPageAIAction),
          },
        });
      }

      groups.push({
        id: "page-ctx-group-ai",
        label: "",
        disabled: false,
        actions: aiItems,
      });
    }

    // ── 5. Block actions (Duplicate & Delete) ────────────────────────────────
    if (!isReadonly && hasTargetBlock && !hasFixedTarget) {
      groups.push({
        id: "page-ctx-group-block",
        label: "",
        disabled: false,
        actions: [
          {
            id: "page-ctx-duplicate",
            label: t["com.myoxus.editor.keyboard.duplicate"](),
            icon: "DuplicateIcon",
            disabled: false,
            run: () => {
              if (controller.duplicateBlockOrSelection(targetBlockId)) {
                changed();
              }
              dismiss();
            },
          },
          {
            id: "page-ctx-delete",
            label: t.Delete(),
            icon: "DeleteIcon",
            variant: "destructive",
            disabled: false,
            run: () => {
              if (controller.deleteBlockOrSelection(targetBlockId)) {
                changed();
              }
              dismiss();
            },
          },
        ],
      });
    }

    return groups;
  }, [
    anchor.blockId,
    canComment,
    changed,
    close,
    controller,
    dismiss,
    docCommentManager,
    docsService,
    enableAI,
    onOpenBuildingBlock,
    onOpenDocumentFields,
    onOpenLink,
    page,
    readonly,
    t,
    view,
    workbench,
  ]);

  if (actions.length === 0) return null;

  const menu = (
    <EditorActionMenu
      key={`${anchor.x}:${anchor.y}`}
      controls={{
        label: t["com.myoxus.editor.context-menu.page"](),
        actions,
        close,
        menuRef: (node) => {
          menuRef.current = node;
        },
        setAnchor: (node) => {
          if (node) {
            Object.assign(node.style, {
              position: "fixed",
              left: `${anchor.x}px`,
              top: `${anchor.y}px`,
              width: "0",
              height: "0",
              pointerEvents: "none",
            });
          }
        },
      }}
    />
  );

  return typeof document !== "undefined"
    ? createPortal(menu, document.body)
    : menu;
}
