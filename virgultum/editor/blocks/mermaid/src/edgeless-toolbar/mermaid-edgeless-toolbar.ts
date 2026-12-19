import { createMermaidMindmapImportMenuItem } from "./mindmap-file-actions.js";
import type { BlockComponent } from "@virgultum/core/runtime";
import { Bound } from "@virgultum/core/primitives/gfx";
import { GfxControllerIdentifier } from "@virgultum/core/runtime/gfx";
import {
  DiagramTemplatePackProviderIdentifier,
  DiagramToolbarTemplateIdentifier,
  type DiagramToolbarTemplateCategory,
  type SeniorTool,
  SeniorToolExtension,
  type ToolBuilder,
} from "@virgultum/canvas/widgets";

import { insertMermaidEdgelessDiagramCommand } from "../commands.js";
import { prepareMermaidFamilySource } from "../families/runtime/registry.js";
import {
  getMermaidInitialSource,
  MERMAID_PRODUCT_DIAGRAM_SPECS,
  MERMAID_PRODUCT_CATEGORY_IDS,
} from "../engine/product-types.js";
import { getMermaidFamilyDiagramCapability } from "../families/registry.js";
import { mermaidMessages } from "../i18n.js";
import { createMermaidMmdImportMenuItem } from "./mmd-file-actions.js";
import {
  EditorI18nProvider,
  editorMessage,
  resolveEditorMessage,
  type SelectionAction,
} from "@virgultum/core/services";

const titleMessage = editorMessage(
  "com.myoxus.editor.toolbar.diagram-templates",
  "Diagram templates",
);
const categoryMessages = {
  processes: editorMessage(
    "com.myoxus.diagrams.catalog.category.processes",
    "Processes",
  ),
  software: editorMessage(
    "com.myoxus.diagrams.catalog.category.software",
    "Software",
  ),
  planning: editorMessage(
    "com.myoxus.diagrams.catalog.category.planning",
    "Planning",
  ),
  data: editorMessage("com.myoxus.diagrams.catalog.category.data", "Data"),
} as const;

/** Read capabilities when the menu opens. Family runtimes themselves import
 * command consumers, so consulting their registry at module load is cyclic. */
export function getMermaidEdgelessToolbarTemplates() {
  const families = new Set<string>();
  return MERMAID_PRODUCT_DIAGRAM_SPECS.filter(({ diagramType }) => {
    const capability = getMermaidFamilyDiagramCapability(diagramType);
    if (
      !capability.visualEditing ||
      !capability.familyId ||
      families.has(capability.familyId)
    )
      return false;
    families.add(capability.familyId);
    return true;
  }).map(({ diagramType, category, label, templateId: id }) => ({
    diagramType,
    category,
    id,
    label,
    source: getMermaidInitialSource(diagramType),
  }));
}

export type MermaidEdgelessToolbarTemplate = ReturnType<
  typeof getMermaidEdgelessToolbarTemplates
>[number];

export async function insertMermaidEdgelessToolbarTemplate(
  edgeless: BlockComponent,
  template: { readonly label: string; readonly source: string },
) {
  await prepareMermaidFamilySource(template.source);
  if (edgeless.store.readonly) return;
  const result = edgeless.std.command.exec(
    insertMermaidEdgelessDiagramCommand,
    {
      source: template.source,
      title: template.label,
    },
  );
  const insertedId = result[1].insertedMermaidBlockId;
  if (result[0] && insertedId) {
    const gfx = edgeless.std.get(GfxControllerIdentifier);
    const owner = gfx.getElementById(insertedId);
    // Collision placement can put a toolbar-created owner offscreen. Reveal
    // this explicit creation without changing positioned paste/import commands.
    if (owner && "xywh" in owner && typeof owner.xywh === "string")
      gfx.fitToScreen({ bounds: [Bound.deserialize(owner.xywh)] });
  }
  return result;
}

type DiagramTemplateMenuEntry = {
  id: string;
  label: string;
  category: DiagramToolbarTemplateCategory;
  run: () => void;
};

function normalizeManagedPackCategory(
  category: string | undefined,
): (typeof MERMAID_PRODUCT_CATEGORY_IDS)[number] {
  const normalized = category?.trim().toLowerCase();
  return (
    MERMAID_PRODUCT_CATEGORY_IDS.find((id) => id === normalized) ?? "processes"
  );
}

export function buildMermaidEdgelessToolbarMenuItems(
  edgeless: BlockComponent,
  query = "",
): SelectionAction[] {
  const i18n = edgeless.std.getOptional(EditorI18nProvider) ?? undefined;
  const collator = new Intl.Collator(i18n?.locale$.value, {
    sensitivity: "base",
    numeric: true,
  });
  const mermaidEntries: DiagramTemplateMenuEntry[] =
    getMermaidEdgelessToolbarTemplates().map((template) => ({
      id: `myoxus-mermaid-edgeless-template-${template.id}`,
      label: template.label,
      category: template.category,
      run: () => void insertMermaidEdgelessToolbarTemplate(edgeless, template),
    }));
  const contributed =
    typeof edgeless.std.provider?.getAll === "function"
      ? Array.from(
          edgeless.std.provider
            .getAll(DiagramToolbarTemplateIdentifier)
            .values(),
        )
      : [];
  const contributedEntries: DiagramTemplateMenuEntry[] = contributed.map(
    (template) => ({
      id: `myoxus-diagram-edgeless-template-${template.id}`,
      label:
        typeof template.label === "string"
          ? template.label
          : resolveEditorMessage(template.label, i18n),
      category: template.category,
      run: () =>
        template.run({
          block: edgeless,
          gfx: edgeless.std.get(GfxControllerIdentifier),
        }),
    }),
  );
  const templates = [...mermaidEntries, ...contributedEntries].sort((a, b) =>
    collator.compare(a.label, b.label),
  );
  const actions = (
    items: readonly DiagramTemplateMenuEntry[],
  ): SelectionAction[] =>
    items.map((template) => ({
      id: template.id,
      label: template.label,
      disabled: edgeless.store.readonly,
      run: template.run,
    }));
  const packProvider =
    edgeless.std.provider?.getOptional?.(
      DiagramTemplatePackProviderIdentifier,
    ) ?? edgeless.std.getOptional?.(DiagramTemplatePackProviderIdentifier);
  const managedPackEntries = packProvider?.getTemplates() ?? [];
  const locale = i18n?.locale$.value;
  const managedPackActions = managedPackEntries.map((entry) => ({
    category: normalizeManagedPackCategory(entry.category),
    action: {
      id: `myoxus-diagram-template-pack-${entry.id}`,
      label: entry.label,
      disabled: edgeless.store.readonly,
      run: () =>
        void entry.run({
          block: edgeless,
          gfx: edgeless.std.get(GfxControllerIdentifier),
        }),
    } satisfies SelectionAction,
    searchText: [entry.label, entry.description ?? "", ...(entry.tags ?? [])]
      .join(" ")
      .toLocaleLowerCase(locale),
  }));
  const imports = [
    createMermaidMmdImportMenuItem(edgeless),
    createMermaidMindmapImportMenuItem(edgeless),
  ];
  const trimmedQuery = query.trim();
  if (trimmedQuery) {
    const tokens = trimmedQuery
      .toLocaleLowerCase(locale)
      .split(/\s+/)
      .filter(Boolean);
    const matches = (text: string) =>
      tokens.every((token) => text.includes(token));
    return [
      ...actions(templates).filter((action) =>
        matches(action.label.toLocaleLowerCase(locale)),
      ),
      ...managedPackActions
        .filter(({ searchText }) => matches(searchText))
        .map(({ action }) => action),
      ...imports.filter((action) =>
        matches(action.label.toLocaleLowerCase(locale)),
      ),
    ];
  }
  return [
    ...MERMAID_PRODUCT_CATEGORY_IDS.map((category): SelectionAction => ({
      id: `mermaid-template-category-${category}`,
      label: resolveEditorMessage(categoryMessages[category], i18n),
      disabled: edgeless.store.readonly,
      control: {
        type: "menu",
        items: actions(
          templates.filter((template) => template.category === category),
        ),
      },
    })),
    ...(managedPackActions.length > 0
      ? [
          {
            id: "mermaid-template-pack",
            label: resolveEditorMessage(titleMessage, i18n),
            disabled: edgeless.store.readonly,
            control: {
              type: "menu" as const,
              items:
                managedPackActions.length <= 12
                  ? managedPackActions.map(({ action }) => action)
                  : MERMAID_PRODUCT_CATEGORY_IDS.map(
                      (category): SelectionAction | null => {
                        const categoryItems = managedPackActions
                          .filter((entry) => entry.category === category)
                          .map(({ action }) => action);
                        if (categoryItems.length === 0) return null;
                        return {
                          id: `mermaid-template-pack-category-${category}`,
                          label: resolveEditorMessage(
                            categoryMessages[category],
                            i18n,
                          ),
                          disabled: edgeless.store.readonly,
                          control: {
                            type: "menu" as const,
                            items: categoryItems,
                          },
                        };
                      },
                    ).filter((item): item is SelectionAction => item !== null),
            },
          } satisfies SelectionAction,
        ]
      : []),
    {
      id: "mermaid-template-imports",
      label: "",
      disabled: edgeless.store.readonly,
      actions: imports,
    },
  ];
}

export const buildMermaidSeniorTool: ToolBuilder<SeniorTool> = ({
  block,
  closeActivePopover,
}) => ({
  name: titleMessage,
  enable: !block.store.readonly,
  content: {
    type: "control",
    controls: {
      action: {
        id: "myoxus-mermaid-edgeless-toolbar-button",
        icon: "DiagramIcon",
        label: resolveEditorMessage(
          titleMessage,
          block.std.getOptional(EditorI18nProvider) ?? undefined,
        ),
        disabled: block.store.readonly,
      },
      menu: {
        searchPlaceholder: mermaidMessages.toolbarSearchPlaceholder(),
        onOpen: () => {
          closeActivePopover();
        },
        actions: (query) => buildMermaidEdgelessToolbarMenuItems(block, query),
      },
    },
  },
});

export const mermaidSeniorTool = SeniorToolExtension(
  "mermaid",
  buildMermaidSeniorTool,
);
