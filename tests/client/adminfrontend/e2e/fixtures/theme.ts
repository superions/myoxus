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

/**
 * Execute an Admin verification body across the given Light/Dark modes and
 * unconditionally restore the server's original theme profile afterward.
 */
export async function withAdminThemeModes(
  adminRequest: APIRequestContext,
  page: Page,
  modes: ReadonlyArray<"light" | "dark">,
  run: (themeMode: "light" | "dark") => Promise<void>,
): Promise<void> {
  const original = await readAdminEffectiveTheme(adminRequest);
  try {
    for (const themeMode of modes) {
      await setAdminThemeProfile(adminRequest, {
        themeSlug: original.theme.slug,
        themeMode,
      });
      await page.emulateMedia({ colorScheme: themeMode });
      await run(themeMode);
    }
  } finally {
    await setAdminThemeProfile(adminRequest, {
      themeSlug: original.theme.slug,
      themeMode: original.themeMode,
    });
  }
}
