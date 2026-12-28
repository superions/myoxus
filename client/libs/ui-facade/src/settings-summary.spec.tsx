// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * @vitest-environment happy-dom
 */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";

import {
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsSummaryCard,
} from "./index";
import { MyoxusUIProvider } from "./provider";

describe("Settings summary & definition numeric zero preservation", () => {
  afterEach(() => cleanup());

  test("renders numeric 0 instead of dropping it inside Mantine Group", () => {
    render(
      <MyoxusUIProvider>
        <SettingsSummaryCard label="Open items" data-testid="summary-zero">
          {0}
        </SettingsSummaryCard>
        <SettingsDefinitionList data-testid="definition-zero">
          <SettingsDefinitionItem label="Members">{0}</SettingsDefinitionItem>
          <SettingsDefinitionItem label="Shared Pages">
            {0}
          </SettingsDefinitionItem>
        </SettingsDefinitionList>
      </MyoxusUIProvider>,
    );

    const summaryValue = screen
      .getByTestId("summary-zero")
      .querySelector('[data-myoxus-ui-role="settings-summary-value"]');
    expect(summaryValue?.textContent).toBe("0");
    expect(
      screen.getByTestId("summary-zero").querySelector(".mantine-Stat-root"),
    ).not.toBeNull();
    expect(
      screen
        .getByTestId("definition-zero")
        .classList.contains("mantine-DataList-root"),
    ).toBe(true);

    const definitionValues = screen
      .getByTestId("definition-zero")
      .querySelectorAll('[data-myoxus-ui-role="settings-definition-value"]');
    expect(definitionValues).toHaveLength(2);
    expect(definitionValues[0]?.textContent).toBe("0");
    expect(definitionValues[1]?.textContent).toBe("0");
    expect((definitionValues[0] as HTMLElement).style.alignItems).toBe(
      "center",
    );
  });

  test("renders SettingsDefinitionItem optional right-aligned action slot", () => {
    render(
      <MyoxusUIProvider>
        <SettingsDefinitionList data-testid="definition-action-list">
          <SettingsDefinitionItem
            label="ACS URL"
            mono
            action={<button type="button">Copy</button>}
          >
            https://myoxus.local/api/saml/acs
          </SettingsDefinitionItem>
        </SettingsDefinitionList>
      </MyoxusUIProvider>,
    );

    const list = screen.getByTestId("definition-action-list");
    const label = list.querySelector<HTMLElement>(
      '[data-myoxus-ui-role="settings-definition-label"]',
    );
    expect(label?.style.alignSelf).toBe("center");
    const actionSlot = list.querySelector(
      '[data-myoxus-ui-role="settings-definition-action"]',
    );
    expect(actionSlot).not.toBeNull();
    expect(screen.getByRole("button", { name: "Copy" })).not.toBeNull();
  });
});
