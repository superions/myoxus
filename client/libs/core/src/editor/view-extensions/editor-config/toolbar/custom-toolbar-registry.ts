// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  type UseSharingUrl,
  copyEditorBlockLink,
} from "@myoxus/core/components/hooks/myoxus/use-share-url";
import { EditorService } from "@myoxus/core/modules/editor";
import type { EditorSettingExt } from "@myoxus/core/modules/editor-setting/entities/editor-setting";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { I18n, i18nTime } from "@myoxus/i18n";
import type { FrameworkProvider } from "@myoxus/infra";
import type { MyoxusIconExportName } from "@myoxus/icons/names";
import { computed } from "@preact/signals-core";
import { copyTextToClipboard } from "@virgultum/core/primitives/utils";
import { editorToast } from "@virgultum/core/utils";
import { BookmarkBlockComponent } from "@virgultum/editor/blocks/bookmark";
import {
  EmbedFigmaBlockComponent,
  EmbedGithubBlockComponent,
  EmbedIframeBlockComponent,
  EmbedLoomBlockComponent,
  EmbedYoutubeBlockComponent,
  getDocContentWithMaxLength,
} from "@virgultum/editor/blocks/embed";
import {
  EmbedLinkedDocBlockComponent,
  EmbedSyncedDocBlockComponent,
} from "@virgultum/editor/blocks/embed-doc";
import { SurfaceRefBlockComponent } from "@virgultum/editor/blocks/surface-ref";
import { toggleEmbedCardEditModal } from "@virgultum/editor/components/embed-card-modal";
import { notifyLinkedDocClearedAliases } from "@virgultum/editor/components/notification";
import { isPeekable, peek } from "@virgultum/editor/components/peek";
import type { MenuContext } from "@virgultum/editor/components/toolbar";
import { MyoxusReference } from "@virgultum/editor/inlines/reference";
import {
  BookmarkBlockModel,
  EmbedIframeBlockModel,
  EmbedLinkedDocModel,
  EmbedSyncedDocModel,
  SurfaceRefBlockSchema,
} from "@virgultum/editor/model";
import { getSelectedModelsCommand } from "@virgultum/editor/shared/commands";
import { ImageSelection } from "@virgultum/editor/shared/selection";
import {
  ActionPlacement,
  CitationProvider,
  EditorI18nProvider,
  GenerateDocUrlProvider,
  OpenDocExtensionIdentifier,
  type OpenDocMode,
  type SelectionAction,
  type ToolbarAction,
  type ToolbarActionGroupGenerator,
  type ToolbarActions,
  type ToolbarContext,
  type ToolbarModuleConfig,
  ToolbarModuleExtension,
  UserProvider,
  editorMessage,
  isRemovedUserInfo,
  resolveEditorText,
} from "@virgultum/editor/shared/services";
import { matchModels } from "@virgultum/editor/shared/utils";
import {
  BlockFlavourIdentifier,
  BlockSelection,
  TextSelection,
} from "@virgultum/editor/std";
import {
  GfxBlockElementModel,
  GfxPrimitiveElementModel,
} from "@virgultum/editor/std/gfx";
import type { ExtensionType } from "@virgultum/editor/store";

import { openDocActions } from "../../editor-view/open-doc";
import {
  copyAsImage,
  createCopyAsPngMenuItem,
  createTaskToolbarActions,
  openTaskCapture,
  taskCaptureModels,
} from "./capture-and-snapshot";
import { snapshotTaskCaptureSelection } from "./task-capture-selection";

type ExternalEmbedCtor =
  | typeof BookmarkBlockComponent
  | typeof EmbedFigmaBlockComponent
  | typeof EmbedGithubBlockComponent
  | typeof EmbedLoomBlockComponent
  | typeof EmbedYoutubeBlockComponent;

type OpenableView =
  | EmbedLinkedDocBlockComponent
  | EmbedSyncedDocBlockComponent
  | MyoxusReference
  | SurfaceRefBlockComponent;

interface ResolvedOpenEntry extends ToolbarAction {
  mode: OpenDocMode;
  shortcut?: string;
}

const EXTERNAL_EMBED_REGISTRY: readonly (readonly [
  string,
  ExternalEmbedCtor,
])[] = [
  ["myoxus:bookmark", BookmarkBlockComponent],
  ["myoxus:surface:bookmark", BookmarkBlockComponent],
  ["myoxus:embed-figma", EmbedFigmaBlockComponent],
  ["myoxus:surface:embed-figma", EmbedFigmaBlockComponent],
  ["myoxus:embed-github", EmbedGithubBlockComponent],
  ["myoxus:surface:embed-github", EmbedGithubBlockComponent],
  ["myoxus:embed-loom", EmbedLoomBlockComponent],
  ["myoxus:surface:embed-loom", EmbedLoomBlockComponent],
  ["myoxus:embed-youtube", EmbedYoutubeBlockComponent],
  ["myoxus:surface:embed-youtube", EmbedYoutubeBlockComponent],
];

const NOTE_CHANNEL_SELECTIONS = [TextSelection, BlockSelection, ImageSelection];

function makeCopyAction(
  id: string,
  tooltipKey: string,
  tooltipFallback: string,
  onRun: (ctx: ToolbarContext) => void,
): ToolbarAction {
  return {
    id,
    icon: "CopyIcon",
    tooltip: editorMessage(tooltipKey, tooltipFallback),
    run: onRun,
  };
}

function makeLabeledMenuAction(
  id: string,
  icon: MyoxusIconExportName,
  key: string,
  fallback: string,
  rest: Omit<ToolbarAction, "id" | "icon" | "label">,
): ToolbarAction {
  return {
    id,
    icon,
    label: editorMessage(key, fallback),
    ...rest,
  };
}

function resolveOpenEntries(
  ctx: ToolbarContext,
  target: OpenableView,
  sameDoc: boolean,
): ResolvedOpenEntry[] {
  const openExt = ctx.std.get(OpenDocExtensionIdentifier);
  const items: ResolvedOpenEntry[] = [];

  openDocActions.forEach((spec, idx) => {
    if (!spec.enabled || !openExt.isAllowed(spec.type)) return;
    if (spec.type === "open-in-center-peek" && !isPeekable(target)) return;

    const mode = spec.type;
    items.push({
      id: `${idx}.${mode}`,
      mode,
      label: spec.label,
      icon: spec.iconName,
      shortcut: spec.shortcut,
      disabled: mode === "open-in-active-view" ? sameDoc : false,
      when: true,
      run: () => {
        if (mode === "open-in-center-peek") peek(target);
        else target.open({ openMode: mode });
      },
    });
  });

  return items;
}

function buildSplitOpenControls(
  settings: EditorSettingExt,
  ctx: ToolbarContext,
  target:
    | EmbedLinkedDocBlockComponent
    | EmbedSyncedDocBlockComponent
    | MyoxusReference,
  sameDoc: boolean,
): ToolbarActions {
  const options = resolveOpenEntries(ctx, target, sameDoc);
  if (options.length === 0) return [];

  const preferred$ = computed(
    () => settings.settingSignal.value.openDocMode ?? "open-in-active-view",
  );
  const primary =
    options.find((opt) => opt.mode === preferred$.value) ?? options[0];

  return [
    {
      ...primary,
      id: "primary",
      showLabel: true,
      tooltip: primary.label,
      label: editorMessage(
        "com.myoxus.editor.edgeless-embed-synced-doc-header.open",
        "Open",
      ),
    },
    {
      id: "modes",
      icon: "ArrowDownSmallIcon",
      label: editorMessage(
        "com.myoxus.editor.toolbar.open-with",
        "Open doc with",
      ),
      control: {
        type: "menu",
        items: options.map((opt) => ({
          ...opt,
          run: (cx) => {
            opt.run?.(cx);
            settings.openDocMode.set(opt.mode);
          },
        })),
      },
    },
  ];
}

function createOpenDocStartGroup(
  ctor:
    typeof EmbedLinkedDocBlockComponent | typeof EmbedSyncedDocBlockComponent,
  settings: EditorSettingExt,
): ToolbarActionGroupGenerator {
  return {
    placement: ActionPlacement.Start,
    id: "A.open-doc",
    generate(ctx) {
      const view = ctx.getCurrentBlockByType(ctor);
      if (!view) return null;
      return {
        actions: buildSplitOpenControls(
          settings,
          ctx,
          view,
          view.model.props.pageId === ctx.store.id,
        ),
      };
    },
  };
}

function createCanvasOpenOverflowGroup(
  ctor:
    typeof EmbedLinkedDocBlockComponent | typeof EmbedSyncedDocBlockComponent,
): ToolbarActionGroupGenerator {
  return {
    placement: ActionPlacement.More,
    id: "Z.c.open-doc",
    generate(ctx) {
      const view = ctx.getCurrentBlockByType(ctor);
      if (!view) return null;
      return {
        actions: resolveOpenEntries(
          ctx,
          view,
          view.model.props.pageId === ctx.store.id,
        ),
      };
    },
  };
}

async function writeLinkToClipboard(
  ctx: ToolbarContext,
  url: string | void | undefined,
  category: "bookmark" | "link" | "linked doc" | "embed iframe block",
  viewType: "card view" | "embed view" | "inline view",
  resetToolbar = false,
): Promise<void> {
  if (typeof url !== "string" || !url) return;
  if (resetToolbar) ctx.reset();
  if (!(await copyTextToClipboard(url))) return;

  editorToast(
    ctx.host,
    editorMessage("Copied link to clipboard", "Copied link to clipboard"),
  );
  ctx.track("CopiedLink", { category, type: viewType, control: "copy link" });
}

function openAliasModal(
  ctx: ToolbarContext,
  view: {
    model: Parameters<typeof toggleEmbedCardEditModal>[1];
    requestUpdate: () => void;
  },
  meta: {
    preview?: Parameters<typeof toggleEmbedCardEditModal>[3];
    onReset?: Parameters<typeof toggleEmbedCardEditModal>[4];
    category: "bookmark" | "link" | "linked doc";
    viewType: "card view" | "embed view";
  },
): void {
  ctx.hide();
  const abort = new AbortController();
  abort.signal.onabort = () => ctx.show();

  toggleEmbedCardEditModal(
    ctx.host,
    view.model,
    "card",
    meta.preview,
    meta.onReset,
    (_std, _comp, props) => {
      ctx.store.updateBlock(view.model, props);
      view.requestUpdate();
      const citation = ctx.std.get(CitationProvider);
      if (citation.isCitationModel(view.model)) citation.trackEvent("Edit");
    },
    abort,
  );

  ctx.track("OpenedAliasPopup", {
    category: meta.category,
    type: meta.viewType,
    control: "edit",
  });
}

function readAuthorMetadataTarget(ctx: ToolbarContext) {
  if (!ctx.features.getFlag("enable_block_meta")) return null;
  if (ctx.selection.filter(BlockSelection).length !== 1) return null;

  const model = ctx.getCurrentModelBy(BlockSelection);
  if (!model || !("props" in model)) return null;

  const props = model.props as Record<string, unknown>;
  const authorId = props["meta:createdBy"];
  const createdAt = props["meta:createdAt"];
  if (
    typeof authorId !== "string" ||
    !authorId ||
    typeof createdAt !== "number" ||
    !Number.isFinite(createdAt)
  ) {
    return null;
  }

  const stamp = new Date(createdAt);
  if (!Number.isFinite(stamp.getTime())) return null;

  const users = ctx.std.getOptional(UserProvider);
  if (!users) return null;
  return { authorId, stamp, users };
}

function hasAuthorMetadata(ctx: ToolbarContext): boolean {
  return readAuthorMetadataTarget(ctx) !== null;
}

function resolveAuthorMetadata(ctx: ToolbarContext): string | null {
  const target = readAuthorMetadataTarget(ctx);
  if (!target) return null;

  const { authorId, stamp, users } = target;
  users.revalidateUserInfo(authorId);

  const info$ = users.userInfo$(authorId);
  const loading$ = users.isLoading$(authorId);
  const displayName$ = computed(() => {
    const info = info$.value;
    if (!info) return loading$.value ? "" : I18n["Unknown User"]();
    return isRemovedUserInfo(info) ? I18n["Deleted User"]() : info.name;
  });

  const authorText = I18n.t("com.myoxus.page.toolbar.created_by", {
    name: displayName$.value,
  });
  const timeText = i18nTime(stamp.toISOString(), {
    absolute: { accuracy: "minute" },
  });
  return `${authorText} · ${timeText}`;
}

function canOfferCopyBlockLink(ctx: ToolbarContext): boolean {
  if (ctx.flags.isHovering()) return false;
  const noteItems = ctx.selection
    .getGroup("note")
    .filter((sel) => NOTE_CHANNEL_SELECTIONS.some((ctor) => sel.is(ctor)));

  if (ctx.isPageMode) {
    const first = noteItems[0];
    if (first?.is(TextSelection)) {
      return (
        !first.isCollapsed() && first.from.length + (first.to?.length ?? 0) > 0
      );
    }
    return noteItems.length > 0;
  }

  return (
    noteItems.length === 0 && ctx.gfx.selection.selectedElements.length === 1
  );
}

function executeCopyBlockLink(ctx: ToolbarContext, baseUrl?: string): void {
  const linkSpec: UseSharingUrl & { baseUrl: string } = {
    workspaceId: ctx.workspace.id,
    pageId: ctx.store.doc.id,
    mode: ctx.editorMode,
    baseUrl: baseUrl ?? location.origin,
  };
  let targetKind = "";

  if (ctx.isPageMode) {
    const [ok, data] = ctx.std.command.exec(getSelectedModelsCommand);
    const models = data.selectedModels ?? [];
    if (!ok || models.length === 0) return;
    linkSpec.blockIds = models.map((m) => m.id);
    targetKind = models[0].flavour;
  } else {
    const item = ctx.gfx.selection.firstElement;
    if (!item) return;
    if (item instanceof GfxPrimitiveElementModel) {
      linkSpec.elementIds = [item.id];
      targetKind = item.type;
    } else if (item instanceof GfxBlockElementModel) {
      linkSpec.blockIds = [item.id];
      targetKind = item.flavour;
    }
  }

  if (!targetKind) return;
  void copyEditorBlockLink(linkSpec, targetKind, ctx.std.clipboard).catch(
    console.error,
  );
}

/** Provides overflow menu items for context-menu consumers outside the floating toolbar. */
export function createToolbarMoreMenuConfig(framework: FrameworkProvider) {
  return {
    actions(ctx: MenuContext): SelectionAction[] {
      const readMode = () => framework.get(EditorService).editor.mode$.value;

      const copyLinkMenuItem = {
        type: "copy-link-to-block",
        icon: "LinkIcon" as const,
        label: editorMessage(
          "com.myoxus.editor.toolbar.copy-link-to-block",
          "Copy link to block",
        ),
        when: (menu: MenuContext) => {
          if (menu.isEmpty()) return false;
          if (readMode() !== "edgeless") return true;
          return menu.selectedBlockModels.length === 0 && !menu.isMultiple();
        },
        action: async (menu: MenuContext) => {
          const { editor } = framework.get(EditorService);
          const mode = editor.mode$.value;
          const opts: UseSharingUrl & { baseUrl: string } = {
            workspaceId: editor.doc.workspace.id,
            pageId: editor.doc.id,
            mode,
            baseUrl:
              framework.get(WorkspaceServerService).server?.baseUrl ??
              location.origin,
          };
          let kind = "";
          if (mode === "page") {
            opts.blockIds = menu.selectedBlockModels.map((m) => m.id);
            kind = menu.selectedBlockModels[0].flavour;
          } else if (menu.firstElement) {
            if (menu.isElement()) {
              opts.elementIds = [menu.firstElement.id];
              kind = (menu.firstElement as GfxPrimitiveElementModel).type;
            } else {
              opts.blockIds = [menu.firstElement.id];
              kind = (menu.firstElement as GfxBlockElementModel).flavour;
            }
          }
          await copyEditorBlockLink(opts, kind, menu.std.clipboard);
          menu.close();
        },
      };

      const taskCaptureMenuItem = {
        type: "capture-as-task",
        icon: "CopyIcon" as const,
        label: editorMessage(
          "com.myoxus.database.tasks.capture",
          "Capture as Task",
        ),
        when: (menu: MenuContext) =>
          !menu.doc.readonly &&
          Boolean(
            snapshotTaskCaptureSelection(menu.std, menu.selectedBlockModels),
          ),
        action: (menu: MenuContext) => {
          if (
            menu.doc.readonly ||
            !snapshotTaskCaptureSelection(menu.std, menu.selectedBlockModels)
          ) {
            return;
          }
          void openTaskCapture(framework, menu.std, menu.selectedBlockModels);
          menu.close();
        },
      };

      const i18n = ctx.std.getOptional(EditorI18nProvider) ?? undefined;
      return [
        createCopyAsPngMenuItem(framework),
        copyLinkMenuItem,
        taskCaptureMenuItem,
      ]
        .filter((item) => item.when(ctx))
        .map((item) => ({
          id: item.type,
          icon: item.icon,
          disabled: false,
          label: resolveEditorText(item.label, i18n) ?? item.type,
          run: () => {
            void item.action(ctx);
          },
        }));
    },
  };
}

function buildGlobalOverflowModule(
  baseUrl?: string,
  framework?: FrameworkProvider,
): ToolbarModuleConfig {
  const { captureAction, insertExistingAction } =
    createTaskToolbarActions(framework);

  return {
    when: (ctx) => ctx.getSurfaceModels().every((m) => !m.isLocked()),
    readonlyTextSelection: (std) => {
      if (!framework) return null;
      const models = taskCaptureModels(std);
      if (!snapshotTaskCaptureSelection(std, models)) return null;
      return [
        {
          id: "a.clipboard",
          placement: ActionPlacement.More,
          actions: [captureAction],
        },
      ];
    },
    actions: [
      {
        placement: ActionPlacement.More,
        id: "a.clipboard",
        actions: [
          captureAction,
          insertExistingAction,
          makeLabeledMenuAction(
            "copy-as-image",
            "CopyAsImgaeIcon",
            "com.myoxus.editor.toolbar.copy-as-image",
            "Copy as Image",
            {
              when: (ctx) =>
                !ctx.flags.isHovering() &&
                ctx.isEdgelessMode &&
                ctx.gfx.selection.selectedElements.length > 0,
              run: (ctx) => copyAsImage(ctx.std),
            },
          ),
          makeLabeledMenuAction(
            "copy-link-to-block",
            "LinkIcon",
            "com.myoxus.editor.toolbar.copy-link-to-block",
            "Copy link to block",
            {
              when: canOfferCopyBlockLink,
              run: (ctx) => executeCopyBlockLink(ctx, baseUrl),
            },
          ),
        ],
      },
      {
        placement: ActionPlacement.More,
        id: "z.block-meta",
        actions: [
          {
            id: "block-meta-display",
            when: hasAuthorMetadata,
            generate: (ctx) => {
              const summary = resolveAuthorMetadata(ctx);
              return summary
                ? { label: summary, disabled: true, showLabel: true }
                : null;
            },
          },
        ],
      },
    ],
  };
}

function buildExternalEmbedModule(
  ctor: ExternalEmbedCtor,
): ToolbarModuleConfig {
  return {
    actions: [
      makeCopyAction(
        "a.copy-link",
        "com.myoxus.editor.toolbar.copy-link",
        "Copy link",
        (ctx) => {
          const model = ctx.getCurrentBlockByType(ctor)?.model;
          if (!model) return;
          const category = matchModels(model, [BookmarkBlockModel])
            ? "bookmark"
            : "link";
          void writeLinkToClipboard(
            ctx,
            model.props.url,
            category,
            "card view",
          );
        },
      ),
      {
        id: "a.preview.after.copy-link-and-edit",
        actions: [
          {
            id: "edit",
            icon: "EditIcon",
            tooltip: editorMessage(
              "com.myoxus.editor.toolbar.edit-description",
              "Edit Description",
            ),
            run: (ctx) => {
              const view = ctx.getCurrentBlockByType(ctor);
              if (!view) return;
              openAliasModal(ctx, view, {
                category: matchModels(view.model, [BookmarkBlockModel])
                  ? "bookmark"
                  : "link",
                viewType: "card view",
              });
            },
          },
        ],
      },
    ],
  };
}

function buildSurfaceRefModule(baseUrl?: string): ToolbarModuleConfig {
  return {
    when: (ctx) => ctx.isPageMode,
    actions: [
      makeLabeledMenuAction(
        "b.open-surface-ref",
        "OpenInNewIcon",
        "com.myoxus.editor.toolbar.open-doc",
        "Open doc",
        {
          when: (ctx) =>
            Boolean(
              ctx.getCurrentBlockByType(SurfaceRefBlockComponent)
                ?.referenceModel,
            ),
          control: (ctx) => {
            const view = ctx.getCurrentBlockByType(SurfaceRefBlockComponent);
            if (!view) return null;
            const entries = resolveOpenEntries(ctx, view, false).map((item) =>
              item.id.endsWith("open-in-active-view")
                ? {
                    ...item,
                    label: editorMessage(
                      "com.myoxus.peek-view-controls.open-doc-in-edgeless",
                      "Open in edgeless",
                    ),
                  }
                : item,
            );
            return entries.length > 0 ? { type: "menu", items: entries } : null;
          },
        },
      ),
      {
        id: "a.clipboard",
        placement: ActionPlacement.More,
        actions: [
          makeLabeledMenuAction(
            "copy-link-to-surface-ref",
            "LinkIcon",
            "com.myoxus.editor.toolbar.copy-original-link",
            "Copy original link",
            {
              when: (ctx) =>
                Boolean(
                  ctx.getCurrentBlockByType(SurfaceRefBlockComponent)
                    ?.referenceModel,
                ),
              run: (ctx) => {
                const ref = ctx.getCurrentBlockByType(
                  SurfaceRefBlockComponent,
                )?.referenceModel;
                if (!ref) return;
                const opts: UseSharingUrl & { baseUrl: string } = {
                  workspaceId: ctx.workspace.id,
                  pageId: ctx.store.doc.id,
                  mode: "edgeless",
                  baseUrl: baseUrl ?? location.origin,
                };
                let kind = "";
                if (ref instanceof GfxPrimitiveElementModel) {
                  opts.elementIds = [ref.id];
                  kind = ref.type;
                } else if (ref instanceof GfxBlockElementModel) {
                  opts.blockIds = [ref.id];
                  kind = ref.flavour;
                }
                void copyEditorBlockLink(opts, kind, ctx.std.clipboard).catch(
                  console.error,
                );
              },
            },
          ),
        ],
      },
    ],
  };
}

function buildInlineRefModule(settings: EditorSettingExt): ToolbarModuleConfig {
  return {
    actions: [
      {
        placement: ActionPlacement.Start,
        id: "A.open-doc",
        generate(ctx) {
          const hovered = ctx.message$.peek()?.element;
          if (!(hovered instanceof MyoxusReference)) return null;
          return {
            actions: buildSplitOpenControls(
              settings,
              ctx,
              hovered,
              hovered.referenceInfo.pageId === ctx.store.id,
            ),
          };
        },
      },
      {
        id: "b.copy-link-and-edit",
        actions: [
          makeCopyAction(
            "copy-link",
            "com.myoxus.editor.toolbar.copy-link",
            "Copy link",
            (ctx) => {
              const hovered = ctx.message$.peek()?.element;
              if (!(hovered instanceof MyoxusReference)) return;
              const { pageId, params } = hovered.referenceInfo;
              const url = ctx.std
                .getOptional(GenerateDocUrlProvider)
                ?.generateDocUrl(pageId, params);
              void writeLinkToClipboard(
                ctx,
                url,
                "linked doc",
                "inline view",
                true,
              );
            },
          ),
        ],
      },
    ],
  };
}

const linkedDocActions: ToolbarActions = [
  makeCopyAction(
    "a.doc-title.after.copy-link",
    "com.myoxus.editor.toolbar.copy-link",
    "Copy link",
    (ctx) => {
      const model = ctx.getCurrentModelByType(EmbedLinkedDocModel);
      if (!model) return;
      const url = ctx.std
        .getOptional(GenerateDocUrlProvider)
        ?.generateDocUrl(model.props.pageId, model.props.params);
      void writeLinkToClipboard(ctx, url, "linked doc", "card view");
    },
  ),
  {
    id: "c.edit-alias",
    icon: "EditIcon",
    tooltip: editorMessage(
      "com.myoxus.editor.toolbar.edit-description",
      "Edit Description",
    ),
    run: (ctx) => {
      const view = ctx.getCurrentBlockByType(EmbedLinkedDocBlockComponent);
      if (!view) return;
      const linkedDoc = ctx.workspace
        .getDoc(view.model.props.pageId)
        ?.getStore();
      openAliasModal(ctx, view, {
        preview: linkedDoc
          ? {
              title: linkedDoc.meta?.title,
              description: getDocContentWithMaxLength(linkedDoc),
            }
          : undefined,
        onReset: (std) => {
          view.refreshData();
          notifyLinkedDocClearedAliases(std);
        },
        category: "linked doc",
        viewType: "embed view",
      });
    },
  },
];

const syncedDocActions: ToolbarActions = [
  {
    placement: ActionPlacement.Start,
    id: "B.copy-link-and-edit",
    actions: [
      makeCopyAction(
        "copy-link",
        "com.myoxus.editor.toolbar.copy-link",
        "Copy link",
        (ctx) => {
          const model = ctx.getCurrentModelByType(EmbedSyncedDocModel);
          if (!model) return;
          const url = ctx.std
            .getOptional(GenerateDocUrlProvider)
            ?.generateDocUrl(model.props.pageId, model.props.params);
          void writeLinkToClipboard(ctx, url, "linked doc", "embed view");
        },
      ),
    ],
  },
];

const iframeToolbarModule: ToolbarModuleConfig = {
  when: (ctx) =>
    Boolean(ctx.getCurrentModelByType(EmbedIframeBlockModel)?.props.url),
  actions: [
    {
      id: "b.copy-link",
      actions: [
        makeCopyAction(
          "copy-link",
          "com.myoxus.editor.toolbar.copy-original-link",
          "Copy original link",
          (ctx) => {
            const model = ctx.getCurrentBlockByType(
              EmbedIframeBlockComponent,
            )?.model;
            if (!model) return;
            const category = matchModels(model, [EmbedIframeBlockModel])
              ? "embed iframe block"
              : "link";
            void writeLinkToClipboard(
              ctx,
              model.props.url,
              category,
              "card view",
            );
          },
        ),
      ],
    },
  ],
};

function bindCustomFlavour(
  flavour: string,
  config: ToolbarModuleConfig,
): ExtensionType {
  return ToolbarModuleExtension({
    id: BlockFlavourIdentifier(`custom:${flavour}`),
    config,
  });
}

/** Registers all client-owned toolbar action modules across page and canvas flavours. */
export function createCustomToolbarExtension(
  settings: EditorSettingExt,
  baseUrl: string,
  framework?: FrameworkProvider,
): ExtensionType[] {
  return [
    bindCustomFlavour(
      "myoxus:*",
      buildGlobalOverflowModule(baseUrl, framework),
    ),
    ...EXTERNAL_EMBED_REGISTRY.map(([flavour, ctor]) =>
      bindCustomFlavour(flavour, buildExternalEmbedModule(ctor)),
    ),
    bindCustomFlavour("myoxus:embed-linked-doc", {
      actions: [
        ...linkedDocActions,
        createOpenDocStartGroup(EmbedLinkedDocBlockComponent, settings),
      ],
    }),
    bindCustomFlavour("myoxus:surface:embed-linked-doc", {
      when: (ctx) => ctx.getSurfaceModels().length === 1,
      actions: [
        ...linkedDocActions,
        createOpenDocStartGroup(EmbedLinkedDocBlockComponent, settings),
        createCanvasOpenOverflowGroup(EmbedLinkedDocBlockComponent),
      ],
    }),
    bindCustomFlavour("myoxus:embed-synced-doc", {
      actions: [
        ...syncedDocActions,
        createOpenDocStartGroup(EmbedSyncedDocBlockComponent, settings),
      ],
    }),
    bindCustomFlavour("myoxus:surface:embed-synced-doc", {
      actions: [{ id: "A.open-doc", when: () => false }],
    }),
    bindCustomFlavour("myoxus:reference", buildInlineRefModule(settings)),
    bindCustomFlavour("myoxus:embed-iframe", iframeToolbarModule),
    bindCustomFlavour("myoxus:surface:embed-iframe", {
      when: (ctx) => ctx.getSurfaceModels().length === 1,
      actions: [...iframeToolbarModule.actions],
    }),
    bindCustomFlavour(
      SurfaceRefBlockSchema.model.flavour,
      buildSurfaceRefModule(baseUrl),
    ),
  ];
}
