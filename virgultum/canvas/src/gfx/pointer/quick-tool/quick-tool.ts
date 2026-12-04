import { DefaultTool } from "@virgultum/canvas-runtime/surface";
import { PanTool } from "@virgultum/canvas-runtime/tools";
import {
  EditorI18nProvider,
  editorMessage,
  resolveEditorMessage,
} from "@virgultum/core/services";
import { QuickToolExtension } from "../../../widgets/edgeless-toolbar/index";

export const defaultQuickTool = QuickToolExtension(
  "default",
  ({ block, gfx, closeActivePopover }) => {
    const mode = gfx.tool.currentToolName$.peek();
    return {
      priority: 100,
      type: "default",
      content: {
        type: "control",
        controls: {
          action: {
            id: "canvas-pointer",
            icon: "SelectIcon",
            label: resolveEditorMessage(
              editorMessage("com.myoxus.keyboardShortcuts.select", "Select"),
              block.std.getOptional(EditorI18nProvider) ?? undefined,
            ),
            shortcut: "V",
            active: mode === "default",
            disabled: false,
            run: () => {
              closeActivePopover();
              gfx.tool.setTool(DefaultTool);
            },
          },
        },
      },
    };
  },
);

export const handQuickTool = QuickToolExtension(
  "pan",
  ({ block, gfx, closeActivePopover }) => {
    const mode = gfx.tool.currentToolName$.peek();
    return {
      priority: 95,
      type: "pan",
      content: {
        type: "control",
        controls: {
          action: {
            id: "canvas-hand",
            icon: "HandIcon",
            label: resolveEditorMessage(
              editorMessage("com.myoxus.keyboardShortcuts.hand", "Hand"),
              block.std.getOptional(EditorI18nProvider) ?? undefined,
            ),
            shortcut: "H",
            active: mode === "pan",
            disabled: false,
            run: () => {
              closeActivePopover();
              gfx.tool.setTool(PanTool, { panning: false });
            },
          },
        },
      },
    };
  },
);
