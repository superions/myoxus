// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * @vitest-environment happy-dom
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  Button,
  Group,
  SettingsControlGroup,
  SettingsRow,
  Slider,
} from "./index";
import { MyoxusUIProvider } from "./provider";

describe("SettingsRow", () => {
  afterEach(() => cleanup());

  test("keeps the label/control layout and implicit control name in native Mantine roles", () => {
    render(
      <MyoxusUIProvider>
        <SettingsRow
          name="Base font size"
          desc="Choose a comfortable default reading size."
          testId="font-size-row"
        >
          <Slider min={12} max={24} value={16} />
        </SettingsRow>
      </MyoxusUIProvider>,
    );

    const row = screen.getByTestId("font-size-row");
    const copy = row.querySelector('[data-myoxus-ui-role="settings-row-copy"]');
    const control = row.querySelector(
      '[data-myoxus-ui-role="settings-row-control"]',
    );

    expect(row.className).toContain("mantine-Group-root");
    expect(copy?.className).toContain("mantine-Stack-root");
    expect(control?.className).toContain("mantine-Group-root");
    expect(
      screen.getByText("Choose a comfortable default reading size.").dataset
        .myoxusUiRole,
    ).toBe("settings-row-description");
    expect(
      screen.getByRole("slider", { name: "Base font size" }),
    ).not.toBeNull();
  });

  test("uses a native button for rows with one row-level action", () => {
    const onClick = vi.fn();

    render(
      <MyoxusUIProvider>
        <SettingsRow
          name="Release notes"
          desc="Read what changed in the most recent update."
          onClick={onClick}
          testId="release-notes-row"
        >
          →
        </SettingsRow>
      </MyoxusUIProvider>,
    );

    const row = screen.getByRole("button", { name: /release notes/i });
    fireEvent.click(row);

    expect(row.tagName).toBe("BUTTON");
    expect(row.className).toContain("mantine-UnstyledButton-root");
    expect(row.dataset.myoxusUiRole).toBe("settings-row");
    expect(onClick).toHaveBeenCalledTimes(1);
  });

  test("preserves visible button labels instead of overwriting them with row titles", () => {
    render(
      <MyoxusUIProvider>
        <SettingsRow name="Email" desc="user@example.com">
          <Button>Change email</Button>
        </SettingsRow>
      </MyoxusUIProvider>,
    );

    const button = screen.getByRole("button", { name: "Change email" });
    expect(button.getAttribute("aria-label")).toBeNull();
  });

  test("never puts aria-label on layout groups and delegates names through SettingsControlGroup", () => {
    render(
      <MyoxusUIProvider>
        <SettingsRow name="Display name" testId="group-row">
          <Group data-testid="layout-group">
            <input aria-label="Display name" />
          </Group>
        </SettingsRow>
        <SettingsRow name="Zoom scale" testId="control-group-row">
          <SettingsControlGroup>
            <Slider min={50} max={200} value={100} />
          </SettingsControlGroup>
        </SettingsRow>
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("layout-group").hasAttribute("aria-label")).toBe(
      false,
    );
    const controlGroup = screen
      .getByTestId("control-group-row")
      .querySelector('[data-myoxus-ui-role="settings-control-group"]');
    expect(controlGroup?.hasAttribute("aria-label")).toBe(false);
    expect(screen.getByRole("slider", { name: "Zoom scale" })).not.toBeNull();
  });
});
