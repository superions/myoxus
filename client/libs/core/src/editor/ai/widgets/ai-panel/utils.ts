import { isInsidePageEditor } from "@virgultum/editor/shared/utils";
import type { EditorHost } from "@virgultum/editor/std";

import type { AIItemGroupConfig } from "../../conversation/types";
import { mergeStreamContent } from "../../engine";
import type { AIActionAnswer } from "../../engine";

export function filterAIItemGroup(
  host: EditorHost,
  configs: AIItemGroupConfig[],
): AIItemGroupConfig[] {
  const editorMode = isInsidePageEditor(host) ? "page" : "edgeless";
  return configs
    .map((group) => ({
      ...group,
      items: group.items.filter((item) =>
        item.showWhen
          ? item.showWhen(host.command.chain(), editorMode, host)
          : true,
      ),
    }))
    .filter((group) => group.items.length > 0);
}

export function mergeAIActionAnswer(answer: AIActionAnswer): string {
  if (answer.streamObjects?.length) {
    return mergeStreamContent(answer.streamObjects);
  }
  return answer.content;
}
