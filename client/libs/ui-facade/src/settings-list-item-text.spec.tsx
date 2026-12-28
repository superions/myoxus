// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * @vitest-environment happy-dom
 */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";

import {
  Button,
  Input,
  SettingsInlineActionRow,
  SettingsListItem,
  SettingsListItemMeta,
  SettingsListItemTitle,
  SettingsSectionDescription,
  SettingsSectionHeading,
} from "./index";
import { MyoxusUIProvider } from "./provider";

describe("Settings list item text roles", () => {
  afterEach(() => cleanup());

  test("exposes shared title and muted meta roles without route-local classes", () => {
    render(
      <MyoxusUIProvider>
        <SettingsListItemTitle>Alpha</SettingsListItemTitle>
        <SettingsListItemMeta>Owner: admin@myoxus.local</SettingsListItemMeta>
      </MyoxusUIProvider>,
    );

    expect(screen.getByText("Alpha").dataset.myoxusUiRole).toBe(
      "settings-list-item-title",
    );
    expect(
      screen.getByText("Owner: admin@myoxus.local").dataset.myoxusUiRole,
    ).toBe("settings-list-item-meta-muted");
  });

  test("keeps active and error meta states semantic for status rows", () => {
    render(
      <MyoxusUIProvider>
        <SettingsListItemMeta tone="active">Gespeichert</SettingsListItemMeta>
        <SettingsListItemMeta tone="error">Fehler</SettingsListItemMeta>
      </MyoxusUIProvider>,
    );

    expect(screen.getByText("Gespeichert").dataset.myoxusUiRole).toBe(
      "settings-list-item-meta-active",
    );
    expect(screen.getByText("Fehler").dataset.myoxusUiRole).toBe(
      "settings-list-item-meta-error",
    );
  });

  test("uses provider-owned text tones and keeps narrow content overflow hooks", () => {
    render(
      <MyoxusUIProvider>
        <SettingsListItemTitle
          lineClamp={2}
          previewFontFamily="Preview Family"
          title="Font preview"
        >
          Font preview
        </SettingsListItemTitle>
        <SettingsListItemMeta breakAnywhere tone="active">
          https://myoxus.local/a-very-long-share-url
        </SettingsListItemMeta>
      </MyoxusUIProvider>,
    );

    const title = screen.getByText("Font preview");
    const active = screen.getByText(
      "https://myoxus.local/a-very-long-share-url",
    );

    expect(title.getAttribute("style")).toContain(
      "color: var(--mantine-color-myoxus-text-primary-text)",
    );
    expect(title.getAttribute("style")).toContain(
      'font-family: "Preview Family"',
    );
    expect(title.getAttribute("style")).toContain("--text-line-clamp: 2");
    expect(title.getAttribute("title")).toBe("Font preview");
    expect(active.getAttribute("style")).toContain(
      "color: var(--mantine-color-myoxus-text-emphasis-text)",
    );
    expect(active.getAttribute("style")).toContain("overflow-wrap: anywhere");
  });

  test("exposes semantic section headings and descriptions through shared typography roles", () => {
    render(
      <MyoxusUIProvider>
        <SettingsSectionHeading level={1}>Organisation</SettingsSectionHeading>
        <SettingsSectionDescription>
          Verwaltet Organisationseinheiten.
        </SettingsSectionDescription>
      </MyoxusUIProvider>,
    );

    const heading = screen.getByRole("heading", {
      level: 1,
      name: "Organisation",
    });
    expect(heading.dataset.myoxusUiRole).toBe(
      "settings-section-heading-level-1",
    );
    expect(
      screen.getByText("Verwaltet Organisationseinheiten.").dataset
        .myoxusUiRole,
    ).toBe("settings-section-description");
  });

  test("SettingsListItem and SettingsInlineActionRow expose canonical settings list and inline add primitives", () => {
    render(
      <MyoxusUIProvider>
        <SettingsInlineActionRow
          data-testid="passkey-add-row"
          action={<Button size="sm">Add passkey</Button>}
        >
          <Input placeholder="Passkey name" />
        </SettingsInlineActionRow>
        <SettingsListItem
          data-testid="session-row"
          title="Chrome · macOS"
          titleTooltip="Mozilla/5.0 (Macintosh; Intel Mac OS X)"
          meta="127.0.0.1 · Active now"
          badge={<span>Current</span>}
          actions={<Button size="sm">Revoke</Button>}
        />
      </MyoxusUIProvider>,
    );

    const passkeyRow = screen.getByTestId("passkey-add-row");
    expect(passkeyRow.dataset.myoxusUiRole).toBe("settings-inline-action-row");
    expect(
      passkeyRow.querySelector(
        '[data-myoxus-ui-role="settings-inline-action-slot"]',
      ),
    ).not.toBeNull();
    expect(screen.getByPlaceholderText("Passkey name")).not.toBeNull();
    const addButton = screen.getByRole("button", { name: "Add passkey" });
    expect(addButton.style.height).toContain("--myoxus-button-height");
    expect(addButton.style.minHeight).toContain("--myoxus-button-height");

    const row = screen.getByTestId("session-row");
    expect(row.dataset.myoxusUiRole).toBe("settings-list-item");
    expect(screen.getByText("Chrome · macOS").getAttribute("title")).toBe(
      "Mozilla/5.0 (Macintosh; Intel Mac OS X)",
    );
    expect(screen.getByText("127.0.0.1 · Active now")).not.toBeNull();
    expect(screen.getByText("Current")).not.toBeNull();
    expect(screen.getByRole("button", { name: "Revoke" })).not.toBeNull();
  });
});
