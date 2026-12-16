// SPDX-License-Identifier: AGPL-3.0-or-later

import { mermaidMessages as messages } from "../../i18n.js";
import type { MermaidFamilyToolbarAction } from "../contracts.js";
export const mermaidKanbanEmbeddedActions: readonly MermaidFamilyToolbarAction[] =
  [
    {
      commandId: "kanban.column.add",
      id: "kanban.add-column",
      get label() {
        return messages.kanbanAddColumn();
      },
    },
    {
      commandId: "kanban.comments",
      id: "kanban.comments",
      get label() {
        return messages.visualComments();
      },
    },
    {
      commandId: "kanban.appearance",
      id: "kanban.appearance",
      get label() {
        return messages.visualAppearance();
      },
    },
    {
      commandId: "kanban.tickets",
      id: "kanban.tickets",
      get label() {
        return messages.kanbanTickets();
      },
    },
    {
      commandId: "kanban.data",
      id: "kanban.data",
      get label() {
        return messages.treemapData();
      },
    },
    {
      commandId: "kanban.more",
      id: "kanban.more",
      get label() {
        return messages.visualMoreActions();
      },
    },
  ];
