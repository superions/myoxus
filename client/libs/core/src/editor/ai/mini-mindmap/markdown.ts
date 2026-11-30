// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { ServiceProvider } from "@virgultum/editor/global/di";
import { MarkdownAdapter } from "@virgultum/editor/shared/adapters";
import type { Store } from "@virgultum/editor/store";
import type { ListItem, Root } from "mdast";

export type MindmapTreeNode = { text: string; children: MindmapTreeNode[] };

/** AI returns one list root. Reject ambiguous forests rather than silently
 * dropping branches; inline formatting contributes its complete visible label. */
export const markdownToMindmap = (
  answer: string,
  doc: Store,
  provider: ServiceProvider,
): MindmapTreeNode | null => {
  const adapter = new MarkdownAdapter(doc.getTransformer(), provider);
  const ast: Root = adapter["_markdownToAst"](answer);
  if (
    ast.children.length !== 1 ||
    ast.children[0]?.type !== "list" ||
    ast.children[0].children.length !== 1
  ) {
    return null;
  }
  const label = (node: {
    type: string;
    value?: string;
    children?: unknown[];
  }): string => {
    if (node.type === "break") return "\n";
    if (typeof node.value === "string") return node.value;
    return (node.children ?? [])
      .map((child) => label(child as Parameters<typeof label>[0]))
      .join("");
  };
  const readItem = (item: ListItem): MindmapTreeNode | null => {
    if (item.type !== "listItem") return null;
    const paragraphs = item.children.filter(
      (child) => child.type === "paragraph",
    );
    if (
      paragraphs.length !== 1 ||
      item.children.some(
        (child) => child.type !== "paragraph" && child.type !== "list",
      )
    ) {
      return null;
    }
    const text = label(paragraphs[0]!);
    if (!text.trim()) return null;
    const children: MindmapTreeNode[] = [];
    for (const list of item.children) {
      if (list.type !== "list") continue;
      for (const child of list.children) {
        const parsed = readItem(child);
        if (!parsed) return null;
        children.push(parsed);
      }
    }
    return { text, children };
  };
  return readItem(ast.children[0].children[0]!);
};
