// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

/**
 * Unified Design & Appearance page for the server-owned global theme model.
 *
 * Consolidates Themes (overview gallery), Colors, Typography, Fonts (library +
 * editor font role coverage), and App/Server Branding into one 5-tab surface.
 * Theme selection, colors, and typography read from AdminRoot's typed
 * Theme/Profile API; app/server brand assets remain isolated on the Brand
 * Identity projection.
 */
import { useI18n } from "@myoxus/i18n";
import {
  MetricStack,
  MyoxusSegmentedControl,
  notify,
  Stack,
  Tabs,
  TabsContent,
} from "@myoxus/ui-facade";
import { useCallback } from "react";

import { AdminPageFrame, AdminPageScroll, AdminSubnav } from "../admin-shell";
import { useUrlSyncedAdminTab } from "../admin-tabs";
import {
  useAppServerBrandingQuery,
  useOrganizationIdentityQuery,
} from "../branding/brand-identity-api";
import {
  useEffectiveThemeProfileQuery,
  useSetThemeProfileMutation,
  useThemeCatalogQuery,
} from "../theme/theme-api";
import { isThemeMode, type ThemeMode } from "../theme/theme-contract";
import { EditorFontsTab } from "../typography/editor-fonts-tab";
import { FontLibraryTab } from "../typography/font-library-tab";
import {
  ScopedTypographyEditor,
  TYPOGRAPHY_TAB_IDS,
} from "../typography/scoped-typography-editor";
import { BrandingTab } from "./tabs/branding-tab";
import { ColorsTab } from "./tabs/colors-tab";
import { resolveThemeDisplayName, ThemeGallery } from "./theme-gallery";

const TABS = [
  { value: "overview", labelKey: "admin.design.tab.overview" },
  { value: "colors", labelKey: "admin.design.tab.colors" },
  { value: "typography", labelKey: "admin.typography.title" },
  { value: "fonts", labelKey: "admin.design.tab.fonts" },
  { value: "branding", labelKey: "admin.design.tab.branding" },
] as const;
const TAB_IDS = TABS.map((tab) => tab.value);

const FONT_SUBTABS = [
  { value: "font-library", labelKey: "admin.typography.tab.font-library" },
  { value: "editor-fonts", labelKey: "admin.typography.tab.editor-fonts" },
] as const;
const FONT_SUBTAB_IDS = FONT_SUBTABS.map((tab) => tab.value);

const CLEAR_SUBTAB = ["subtab"] as const;

export function DesignPage() {
  const i18n = useI18n();
  const [activeTab, setActiveTab] = useUrlSyncedAdminTab(TAB_IDS, "overview", {
    clearParams: CLEAR_SUBTAB,
  });
  const [typographySubtab, setTypographySubtab] = useUrlSyncedAdminTab(
    TYPOGRAPHY_TAB_IDS,
    "hierarchy",
    { paramName: "subtab" },
  );
  const [fontsSubtab, setFontsSubtab] = useUrlSyncedAdminTab(
    FONT_SUBTAB_IDS,
    "font-library",
    { paramName: "subtab" },
  );
  const { themes, fontFamilies } = useThemeCatalogQuery();
  const { profile } = useEffectiveThemeProfileQuery(null);
  const { branding } = useAppServerBrandingQuery();
  const { identity } = useOrganizationIdentityQuery();
  const { setThemeProfile, isMutating } = useSetThemeProfileMutation();

  const activeTheme =
    profile?.theme ??
    themes.find((theme) => theme.isDefault) ??
    themes[0] ??
    null;
  const activeMode = isThemeMode(profile?.themeMode)
    ? profile?.themeMode
    : "system";

  const persistTheme = useCallback(
    async (themeSlug: string, themeMode: ThemeMode) => {
      if (!themeSlug) return;
      try {
        await setThemeProfile({ themeSlug, themeMode });
        notify.success({ title: i18n.t("admin.state.saved") });
      } catch (error) {
        const message = error instanceof Error ? error.message : undefined;
        notify.error({
          title: message ?? i18n.t("admin.design.failed-save"),
        });
      }
    },
    [i18n, setThemeProfile],
  );

  const handleSelectPreset = useCallback(
    (slug: string) => {
      if (slug === activeTheme?.slug) return;
      void persistTheme(slug, activeMode);
    },
    [activeMode, activeTheme?.slug, persistTheme],
  );

  const handleSelectMode = useCallback(
    (mode: ThemeMode) => {
      if (mode === activeMode || !activeTheme?.slug) return;
      void persistTheme(activeTheme.slug, mode);
    },
    [activeMode, activeTheme?.slug, persistTheme],
  );

  return (
    <AdminPageFrame
      title={i18n.t("admin.design.title")}
      routeAnchor="admin-route-design"
      actions={
        <MetricStack
          data-myoxus-ui-role="design-hero-metrics"
          rows={[
            {
              label: i18n.t("admin.design.hero.themes"),
              value: String(themes.length),
            },
            {
              label: i18n.t("admin.design.hero.active-theme"),
              value: activeTheme
                ? resolveThemeDisplayName(i18n, activeTheme)
                : "-",
            },
            {
              label: i18n.t("admin.design.tab.fonts"),
              value: String(fontFamilies.length),
            },
          ]}
        />
      }
    >
      <Tabs
        value={activeTab}
        onValueChange={setActiveTab}
        layout="page"
        variant="default"
      >
        <AdminSubnav
          items={TABS.map(({ value, labelKey }) => ({
            value,
            label: i18n.t(labelKey as never),
            testId: `design-tab-${value}`,
          }))}
        />

        <AdminPageScroll gap="spacious">
          <TabsContent value="overview" forceMount>
            <ThemeGallery
              themes={themes}
              activePreset={activeTheme?.slug ?? null}
              activeMode={activeMode}
              onSelectPreset={handleSelectPreset}
              onSelectMode={handleSelectMode}
              isSaving={isMutating}
            />
          </TabsContent>

          <TabsContent value="colors" forceMount>
            <ColorsTab theme={activeTheme} />
          </TabsContent>

          <TabsContent value="typography" data-testid="design-typography-tab">
            <ScopedTypographyEditor
              workspaceId={null}
              layout="page"
              activeTab={typographySubtab}
              onActiveTabChange={setTypographySubtab}
            />
          </TabsContent>

          <TabsContent value="fonts" data-testid="design-fonts-tab">
            <Stack>
              <MyoxusSegmentedControl
                aria-label={i18n.t("admin.design.tab.fonts")}
                testId="design-fonts-subnav"
                value={fontsSubtab}
                onChange={setFontsSubtab}
                data={FONT_SUBTABS.map(({ value, labelKey }) => ({
                  value,
                  label: i18n.t(labelKey as never),
                  testId: `typography-tab-${value}`,
                }))}
              />
              {fontsSubtab === "font-library" ? (
                <FontLibraryTab fontFamilies={fontFamilies} />
              ) : (
                <EditorFontsTab
                  theme={activeTheme}
                  fontFamilies={fontFamilies}
                />
              )}
            </Stack>
          </TabsContent>

          <TabsContent value="branding" forceMount>
            <BrandingTab
              branding={branding ?? null}
              organizationIdentity={identity ?? null}
            />
          </TabsContent>
        </AdminPageScroll>
      </Tabs>
    </AdminPageFrame>
  );
}

export { DesignPage as Component };
