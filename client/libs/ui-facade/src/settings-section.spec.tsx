// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * @vitest-environment happy-dom
 */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";

import {
  SettingHeader,
  SettingsDetailHeader,
  SettingsPanelTitle,
  SettingsSection,
  SettingsSidebarTitle,
  SettingsStickyActionBar,
} from "./index";
import { MyoxusUIProvider } from "./provider";

describe("SettingsSection", () => {
  afterEach(() => cleanup());

  test("uses the shared native Card and Stack hierarchy for a titled section", () => {
    render(
      <MyoxusUIProvider>
        <SettingsSection
          title="Sharing defaults"
          description="Control how this workspace is shared."
          actions={<button type="button">Save changes</button>}
          testId="sharing-section"
        >
          Settings content
        </SettingsSection>
      </MyoxusUIProvider>,
    );

    const section = screen.getByTestId("sharing-section");
    const heading = section.querySelector(
      '[data-myoxus-ui-role="settings-section-heading"]',
    );

    expect(section.className).toContain("mantine-Card-root");
    expect(section.dataset.myoxusUiRole).toBe("settings-panel");
    expect(heading?.className).toContain("mantine-Stack-root");
    const title = screen.getByRole("heading", { name: "Sharing defaults" });
    expect(title.tagName).toBe("H3");
    expect(title.className).toContain("mantine-Title-root");
    expect(title.style.getPropertyValue("--title-fz")).toContain(
      "--mantine-font-size-card-title",
    );
    expect(title.style.fontSize).toBe("");
    expect(screen.getByRole("button", { name: "Save changes" })).not.toBeNull();
  });

  test("keeps danger border semantics and makes disabled sections inert", () => {
    render(
      <MyoxusUIProvider>
        <SettingsSection
          danger
          testId="danger-section"
          title="Delete workspace"
        >
          Danger content
        </SettingsSection>
        <SettingsSidebarTitle>Workspace settings</SettingsSidebarTitle>
        <SettingsPanelTitle danger>Destructive actions</SettingsPanelTitle>
        <SettingsSection
          disabled
          testId="disabled-section"
          title="Compliance lock"
        >
          Disabled content
        </SettingsSection>
      </MyoxusUIProvider>,
    );

    const danger = screen.getByTestId("danger-section");
    const disabled = screen.getByTestId("disabled-section");

    expect(danger.dataset.myoxusUiRole).toBe("settings-danger-zone");
    expect(danger.getAttribute("style")).toContain("border-color");
    expect(disabled.getAttribute("aria-disabled")).toBe("true");
    expect(disabled.hasAttribute("inert")).toBe(true);
    const sidebarTitle = screen.getByRole("heading", {
      name: "Workspace settings",
      level: 2,
    });
    expect(sidebarTitle.style.getPropertyValue("--title-fz")).toContain(
      "--mantine-font-size-heading-small",
    );
    expect(sidebarTitle.style.fontSize).toBe("");
    expect(screen.getByText("Destructive actions").style.color).toContain(
      "--mantine-color-myoxus-text-danger-text",
    );
  });

  test("SettingsStickyActionBar stays flat when clean and elevates into a sticky Paper surface when dirty", () => {
    const { rerender } = render(
      <MyoxusUIProvider>
        <SettingsStickyActionBar
          elevated={false}
          status={<span>Unsaved changes</span>}
          data-testid="sticky-save-bar"
        >
          <button type="button">Save</button>
        </SettingsStickyActionBar>
      </MyoxusUIProvider>,
    );

    const flatBar = screen.getByTestId("sticky-save-bar");
    expect(flatBar.dataset.elevated).toBe("false");
    expect(flatBar.className).not.toContain("mantine-Paper-root");
    expect(screen.queryByText("Unsaved changes")).toBeNull();

    rerender(
      <MyoxusUIProvider>
        <SettingsStickyActionBar
          elevated
          fullSpan
          status={<span>Unsaved changes</span>}
          data-testid="sticky-save-bar"
        >
          <button type="button">Save</button>
        </SettingsStickyActionBar>
      </MyoxusUIProvider>,
    );

    const elevatedBar = screen.getByTestId("sticky-save-bar");
    expect(elevatedBar.dataset.elevated).toBe("true");
    expect(elevatedBar.className).toContain("mantine-Paper-root");
    expect(elevatedBar.style.position).toBe("sticky");
    expect(screen.getByText("Unsaved changes")).not.toBeNull();
  });

  test("SettingHeader promotes h1 to section-title while preserving italic subtitle", () => {
    render(
      <MyoxusUIProvider>
        <SettingHeader
          title="Appearance"
          subtitle="Customize theme and colors."
        />
      </MyoxusUIProvider>,
    );

    const title = screen.getByRole("heading", { level: 1, name: "Appearance" });
    expect(title.style.getPropertyValue("--title-fz")).toContain(
      "--mantine-font-size-section-title",
    );
    const subtitle = screen.getByText("Customize theme and colors.");
    expect(subtitle.dataset.myoxusUiRole).toBe("settings-description");
    expect(subtitle.style.fontStyle).toBe("italic");
  });

  test("SettingsDetailHeader renders flush unframed by default and opts into framed Paper", () => {
    const { rerender } = render(
      <MyoxusUIProvider>
        <SettingsDetailHeader
          title="Overview"
          headingLevel={2}
          data-testid="detail-header"
        />
      </MyoxusUIProvider>,
    );

    const unframed = screen.getByTestId("detail-header");
    expect(unframed.dataset.framed).toBe("false");
    expect(unframed.dataset.divider).toBe("true");
    expect(unframed.className).not.toContain("mantine-Paper-root");

    rerender(
      <MyoxusUIProvider>
        <SettingsDetailHeader
          title="Overview"
          headingLevel={2}
          framed
          data-testid="detail-header"
        />
      </MyoxusUIProvider>,
    );

    const framed = screen.getByTestId("detail-header");
    expect(framed.dataset.framed).toBe("true");
    expect(framed.dataset.divider).toBe("false");
    expect(framed.querySelector(".mantine-Divider-root")).toBeNull();
    expect(framed.className).toContain("mantine-Paper-root");
  });
});
