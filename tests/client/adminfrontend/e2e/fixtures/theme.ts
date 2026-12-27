// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { type APIRequestContext, expect, type Page } from "@playwright/test";

import { gqlRequest } from "./auth";

export type AdminThemeMode = "light" | "dark" | "system";

export interface AdminThemeProfileSnapshot {
  themeMode: AdminThemeMode;
  theme: {
    slug: string;
  };
}

export async function readAdminEffectiveTheme(
  adminRequest: APIRequestContext,
): Promise<AdminThemeProfileSnapshot> {
  const data = await gqlRequest<{
    admin: { effectiveThemeProfile: AdminThemeProfileSnapshot };
  }>(
    adminRequest,
    `query ReadAdminEffectiveTheme {
      admin {
        effectiveThemeProfile {
          themeMode
          theme { slug }
        }
      }
    }`,
  );
  return data.admin.effectiveThemeProfile;
}

export async function setAdminThemeProfile(
  adminRequest: APIRequestContext,
  input: { themeSlug: string; themeMode: AdminThemeMode },
): Promise<AdminThemeProfileSnapshot> {
  const data = await gqlRequest<{
    admin: { setThemeProfile: AdminThemeProfileSnapshot };
  }>(
    adminRequest,
    `mutation SetAdminThemeProfile($input: SetThemeProfileInput!) {
      admin {
        setThemeProfile(input: $input) {
          themeMode
          theme { slug }
        }
      }
    }`,
    { input },
  );
  return data.admin.setThemeProfile;
}

/**
 * Wait until both Mantine and Myoxus root attributes converge to the expected
 * Light or Dark color scheme (avoiding stale `localStorage["myoxus-theme"]`
 * races between consecutive theme iterations in the same BrowserContext).
 */
export async function waitForAdminColorScheme(
  page: Page,
  expectedMode: "light" | "dark",
): Promise<void> {
  await expect
    .poll(
      () =>
        page.evaluate(() => ({
          mantine: document.documentElement.getAttribute(
            "data-mantine-color-scheme",
          ),
          theme: document.documentElement.dataset.theme ?? null,
        })),
      {
        message: `Admin DOM must converge to ${expectedMode} color scheme`,
        timeout: 15_000,
      },
    )
    .toEqual({ mantine: expectedMode, theme: expectedMode });
}

export async function readAdminAccountColorMode(
  adminRequest: APIRequestContext,
): Promise<AdminThemeMode | null> {
  const data = await gqlRequest<{
    currentUser: {
      preferences: { values: { colorMode: AdminThemeMode | null } };
    };
  }>(
    adminRequest,
    `query ReadAdminAccountColorMode {
      currentUser {
        preferences {
          values { colorMode }
        }
      }
    }`,
  );
  return data.currentUser.preferences.values.colorMode;
}

export async function setAdminAccountColorMode(
  adminRequest: APIRequestContext,
  colorMode: AdminThemeMode | null,
): Promise<void> {
  await gqlRequest<{
    updatePreferences: { effectiveValues: { colorMode: string } };
  }>(
    adminRequest,
    `mutation SetAdminAccountColorMode($input: UpdateUserPreferencesInput!) {
      updatePreferences(input: $input) {
        effectiveValues { colorMode }
      }
    }`,
    { input: { colorMode } },
  );
}

/**
 * Restore account colorMode and server theme profile independently so a failure
 * in one cleanup request neither skips the other nor masks an earlier test error.
 */
export async function restoreAdminThemeState(
  adminRequest: APIRequestContext,
  original: {
    themeSlug: string;
    themeMode: AdminThemeMode;
    colorMode: AdminThemeMode | null;
  },
): Promise<void> {
  const results = await Promise.allSettled([
    setAdminAccountColorMode(adminRequest, original.colorMode),
    setAdminThemeProfile(adminRequest, {
      themeSlug: original.themeSlug,
      themeMode: original.themeMode,
    }),
  ]);
  for (const result of results) {
    if (result.status === "rejected") {
      console.warn(
        `[admin-e2e] theme cleanup warning: ${String(result.reason)}`,
      );
    }
  }
}

/**
 * Execute an Admin verification body across the given Light/Dark modes and
 * unconditionally restore both the server theme profile and the authenticated
 * account's color-mode preference afterward.
 */
export async function withAdminThemeModes(
  adminRequest: APIRequestContext,
  page: Page,
  modes: ReadonlyArray<"light" | "dark">,
  run: (themeMode: "light" | "dark") => Promise<void>,
): Promise<void> {
  const original = await readAdminEffectiveTheme(adminRequest);
  const originalColorMode = await readAdminAccountColorMode(adminRequest);
  try {
    for (const themeMode of modes) {
      await setAdminThemeProfile(adminRequest, {
        themeSlug: original.theme.slug,
        themeMode,
      });
      await setAdminAccountColorMode(adminRequest, themeMode);
      await page.emulateMedia({ colorScheme: themeMode });
      await run(themeMode);
    }
  } finally {
    await restoreAdminThemeState(adminRequest, {
      themeSlug: original.theme.slug,
      themeMode: original.themeMode,
      colorMode: originalColorMode,
    });
  }
}
