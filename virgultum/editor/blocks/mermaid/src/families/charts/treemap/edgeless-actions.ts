// SPDX-License-Identifier: AGPL-3.0-or-later

import { mermaidMessages } from "../../../i18n.js";
import type { MermaidFamilyToolbarAction } from "../../contracts.js";

/** Treemap domain actions render inside the embedded owner, never beside it. */
export const mermaidTreemapEmbeddedActions: readonly MermaidFamilyToolbarAction[] =
  [
    {
      commandId: "treemap.section.add",
      id: "treemap.add-section",
      get label() {
        return mermaidMessages.treemapAddSection();
      },
    },
    {
      commandId: "treemap.leaf.add",
      id: "treemap.add-leaf",
      get label() {
        return mermaidMessages.treemapAddLeaf();
      },
    },
    {
      commandId: "treemap.data.toggle",
      id: "treemap.data",
      get label() {
        return mermaidMessages.treemapData();
      },
    },
    {
      commandId: "treemap.classes.open",
      id: "treemap.classes",
      get label() {
        return mermaidMessages.treemapClasses();
      },
    },
    {
      commandId: "treemap.comments.open",
      id: "treemap.comments",
      get label() {
        return mermaidMessages.visualComments();
      },
    },
    {
      commandId: "treemap.appearance.open",
      id: "treemap.appearance",
      get label() {
        return mermaidMessages.visualAppearance();
      },
    },
    {
      commandId: "treemap.more.open",
      id: "treemap.more",
      get label() {
        return mermaidMessages.visualMoreActions();
      },
    },
  ];
