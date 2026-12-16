// SPDX-License-Identifier: AGPL-3.0-or-later

import { mermaidMessages } from "../../i18n.js";
import type { MermaidFamilyToolbarAction } from "../contracts.js";

/** Gantt domain actions render inside the embedded owner, never beside it. */
export const mermaidGanttEmbeddedActions: readonly MermaidFamilyToolbarAction[] =
  [
    {
      commandId: "gantt.task.add",
      id: "gantt.add-task",
      get label() {
        return mermaidMessages.ganttAddTask();
      },
    },
    {
      commandId: "gantt.task.add-milestone",
      id: "gantt.add-milestone",
      get label() {
        return mermaidMessages.ganttAddMilestone();
      },
    },
    {
      commandId: "gantt.section.add",
      id: "gantt.add-section",
      get label() {
        return mermaidMessages.ganttAddSection();
      },
    },
    {
      commandId: "gantt.dependency.create",
      id: "gantt.dependency",
      get label() {
        return mermaidMessages.ganttDependency();
      },
    },
    {
      commandId: "gantt.comments.open",
      id: "gantt.comments",
      get label() {
        return mermaidMessages.visualComments();
      },
    },
    {
      commandId: "gantt.appearance.open",
      id: "gantt.appearance",
      get label() {
        return mermaidMessages.visualAppearance();
      },
    },
    {
      commandId: "gantt.more.open",
      id: "gantt.more",
      get label() {
        return mermaidMessages.visualMoreActions();
      },
    },
  ];
