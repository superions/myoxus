import type {
  EditorCanvasToolbarItem,
  EditorI18nMessage,
  SelectionAction,
} from "@virgultum/core/services";
import { createIdentifier } from "@virgultum/core/primitives/di";
import type { BlockComponent } from "@virgultum/core/runtime";
import type { GfxController } from "@virgultum/core/runtime/gfx";
import type { ExtensionType } from "@virgultum/core/store";

export interface QuickTool {
  type?: string;
  enable?: boolean;
  content: EditorCanvasToolbarItem;
  /**
   * if not configured, the tool will not be shown in dense mode
   */
  menu?: SelectionAction;
  priority?: number;
}

export interface SeniorTool {
  /**
   * Used to show in nav-button's tooltip
   */
  name: string | EditorI18nMessage;
  content: EditorCanvasToolbarItem;
  enable?: boolean;
}

export type ToolBuilder<T> = (options: {
  block: BlockComponent;
  gfx: GfxController;
  closeActivePopover: () => void;
}) => T;

export type DiagramToolbarTemplateCategory =
  "processes" | "software" | "planning" | "data";

export interface DiagramToolbarTemplate {
  id: string;
  label: string | EditorI18nMessage;
  category: DiagramToolbarTemplateCategory;
  run: (options: { block: BlockComponent; gfx: GfxController }) => void;
}

export interface DiagramTemplatePackEntry {
  id: string;
  label: string;
  category: DiagramToolbarTemplateCategory;
  description?: string;
  tags?: readonly string[];
  run: (options: {
    block: BlockComponent;
    gfx: GfxController;
  }) => void | Promise<void>;
}

export interface DiagramTemplatePackProvider {
  getTemplates: () => readonly DiagramTemplatePackEntry[];
}

export const QuickToolIdentifier = createIdentifier<ToolBuilder<QuickTool>>(
  "edgeless-quick-tool",
);
export const SeniorToolIdentifier = createIdentifier<ToolBuilder<SeniorTool>>(
  "edgeless-senior-tool",
);
export const DiagramToolbarTemplateIdentifier =
  createIdentifier<DiagramToolbarTemplate>("edgeless-diagram-toolbar-template");
export const DiagramTemplatePackProviderIdentifier =
  createIdentifier<DiagramTemplatePackProvider>(
    "edgeless-diagram-template-pack-provider",
  );

export const QuickToolExtension = (
  id: string,
  builder: ToolBuilder<QuickTool>,
): ExtensionType => {
  return {
    setup: (di) => {
      di.addImpl(QuickToolIdentifier(id), () => builder);
    },
  };
};

export const SeniorToolExtension = (
  id: string,
  builder: ToolBuilder<SeniorTool>,
): ExtensionType => {
  return {
    setup: (di) => {
      di.addImpl(SeniorToolIdentifier(id), () => builder);
    },
  };
};

/**
 * Registers a diagram template entry inside the Edgeless Diagram templates
 * menu without coupling sibling diagram block packages to each other.
 */
export const DiagramToolbarTemplateExtension = (
  id: string,
  template: DiagramToolbarTemplate,
): ExtensionType => {
  return {
    setup: (di) => {
      di.addImpl(DiagramToolbarTemplateIdentifier(id), () => template);
    },
  };
};

/**
 * Registers a host-provided managed diagram template pack for the Edgeless
 * Diagram menu without Virgultum depending on Core or GraphQL services.
 */
export const DiagramTemplatePackProviderExtension = (
  provider: DiagramTemplatePackProvider,
): ExtensionType => {
  return {
    setup: (di) => {
      di.addImpl(DiagramTemplatePackProviderIdentifier, () => provider);
    },
  };
};
