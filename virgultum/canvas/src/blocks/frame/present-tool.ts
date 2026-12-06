import { BaseTool } from "@virgultum/core/runtime/gfx";

import type { NavigatorMode } from "./frame-manager";

export type PresentToolOption = {
  mode?: NavigatorMode;
  restoredAfterPan?: boolean;
  startFrameId?: string;
};

export class PresentTool extends BaseTool<PresentToolOption> {
  static override toolName: string = "frameNavigator";
}
