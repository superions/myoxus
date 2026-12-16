// SPDX-License-Identifier: AGPL-3.0-or-later

import { mermaidMessages as messages } from "../../i18n.js";
import type { MermaidFamilyToolbarAction } from "../contracts.js";
export const mermaidJourneyEmbeddedActions: readonly MermaidFamilyToolbarAction[] =
  [
    {
      commandId: "journey.section.add",
      id: "journey.add-section",
      get label() {
        return messages.journeyAddSection();
      },
    },
    {
      commandId: "journey.step.add",
      id: "journey.add-step",
      get label() {
        return messages.journeyAddStep();
      },
    },
    {
      commandId: "journey.comments",
      id: "journey.comments",
      get label() {
        return messages.visualComments();
      },
    },
    {
      commandId: "journey.appearance",
      id: "journey.appearance",
      get label() {
        return messages.visualAppearance();
      },
    },
    {
      commandId: "journey.actors",
      id: "journey.actors",
      get label() {
        return messages.journeyActors();
      },
    },
    {
      commandId: "journey.accessibility",
      id: "journey.accessibility",
      get label() {
        return messages.visualAccessibility();
      },
    },
    {
      commandId: "journey.data",
      id: "journey.data",
      get label() {
        return messages.treemapData();
      },
    },
    {
      commandId: "journey.more",
      id: "journey.more",
      get label() {
        return messages.visualMoreActions();
      },
    },
  ];
