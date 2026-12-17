// SPDX-License-Identifier: AGPL-3.0-or-later

import { mermaidMessages } from "../../../i18n.js";
import type { MermaidFamilyToolbarAction } from "../../contracts.js";

/** XY contributes only local actions inside the existing embedded Note owner. */
export const mermaidXyEmbeddedActions: ReadonlyArray<MermaidFamilyToolbarAction> =
  [
    {
      commandId: "xy.plot.add",
      id: "xy.add-plot",
      get label() {
        return mermaidMessages.xyAddPlot();
      },
    },
    {
      commandId: "xy.category.add",
      id: "xy.add-category",
      get label() {
        return mermaidMessages.chartAddCategory();
      },
    },
    {
      commandId: "xy.data.toggle",
      id: "xy.data",
      get label() {
        return mermaidMessages.pieData();
      },
    },
    {
      commandId: "xy.axes.open",
      id: "xy.axes",
      get label() {
        return mermaidMessages.xyAxes();
      },
    },
    {
      commandId: "xy.comments.open",
      id: "xy.comments",
      get label() {
        return mermaidMessages.visualComments();
      },
    },
    {
      commandId: "xy.appearance.open",
      id: "xy.appearance",
      get label() {
        return mermaidMessages.visualAppearance();
      },
    },
    {
      commandId: "xy.more.open",
      id: "xy.more",
      get label() {
        return mermaidMessages.visualMoreActions();
      },
    },
  ];
