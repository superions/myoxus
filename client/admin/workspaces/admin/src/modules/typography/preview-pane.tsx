/**
 * Typography — global live preview pane.
 *
 * Renders a representative document snippet (h1..h5, paragraph, inline code,
 * blockquote, link, code block) using the live draft tokens and the active
 * theme's real paper/ink/link/code colors across Light and Dark preview modes.
 */
import { useI18n } from "@myoxus/i18n";
import {
  AuthoringColorPreview,
  AuthoringColorPreviewSample,
  AuthoringTypographyCode,
  AuthoringTypographyHeading,
  AuthoringTypographyLink,
  AuthoringTypographyQuote,
  AuthoringTypographyText,
  MyoxusSegmentedControl,
  SettingsStatusText,
  SettingsToolbar,
  Stack,
} from "@myoxus/ui-facade";
import { useMyoxusTheme } from "@myoxus/ui-facade/provider";
import { useState } from "react";

import { designColorPreviewStyle } from "../design/preview-styles";
import {
  type ColorMode,
  getThemeColors,
  type ThemeDefinition,
  type ThemeTypographyStyle,
} from "../theme/theme-contract";
import type { TypographyTokens } from "./api";
import {
  typographyFullPreviewStyle,
  typographyThemeStylePreviewStyle,
} from "./preview-styles";

const PREVIEW_MODES: readonly ColorMode[] = ["light", "dark"];

export function PreviewPane({
  tokens,
  codeBlockStyle,
  theme = null,
}: {
  tokens: TypographyTokens;
  codeBlockStyle: ThemeTypographyStyle | null;
  theme?: ThemeDefinition | null;
}) {
  const i18n = useI18n();
  const { resolvedTheme } = useMyoxusTheme();
  const [modeOverride, setModeOverride] = useState<ColorMode | null>(null);
  const previewMode: ColorMode =
    modeOverride ?? (resolvedTheme === "dark" ? "dark" : "light");
  const themeColors =
    getThemeColors(theme, previewMode) ?? getThemeColors(theme, "light");

  const previewStyle = {
    ...(themeColors ? designColorPreviewStyle(themeColors) : {}),
    ...typographyFullPreviewStyle(tokens),
    ...(codeBlockStyle
      ? typographyThemeStylePreviewStyle(codeBlockStyle, "code-block")
      : typographyThemeStylePreviewStyle(
          {
            styleKey: "code.block",
            fontFamily: tokens.mono.family,
            cssFamily: tokens.mono.cssFamily,
            fontWeight: tokens.mono.weight,
            sizePx: tokens.mono.size,
          },
          "code-block",
        )),
  };

  return (
    <Stack>
      <SettingsToolbar justify="space-between" align="center">
        <SettingsStatusText>
          {i18n.t("admin.typography.preview.title")}
        </SettingsStatusText>
        <MyoxusSegmentedControl
          aria-label={i18n.t("admin.design.gallery.mode-label")}
          testId="typography-preview-mode-switch"
          value={previewMode}
          onChange={(value) => setModeOverride(value as ColorMode)}
          data={PREVIEW_MODES.map((candidate) => ({
            value: candidate,
            label: i18n.t(`admin.design.mode.${candidate}` as never),
            testId: `typography-preview-mode-${candidate}`,
          }))}
        />
      </SettingsToolbar>
      <AuthoringColorPreview
        data-testid="typography-preview-pane"
        data-mantine-color-scheme={previewMode}
        data-theme={previewMode}
        style={previewStyle}
      >
        <AuthoringColorPreviewSample>
          <Stack>
            <AuthoringTypographyHeading level={1}>
              {i18n.t("admin.typography.preview.h1")}
            </AuthoringTypographyHeading>
            <AuthoringTypographyHeading level={2}>
              {i18n.t("admin.typography.preview.h2")}
            </AuthoringTypographyHeading>
            <AuthoringTypographyHeading level={3}>
              {i18n.t("admin.typography.preview.h3")}
            </AuthoringTypographyHeading>
            <AuthoringTypographyHeading level={4}>
              {i18n.t("admin.typography.preview.h4")}
            </AuthoringTypographyHeading>
            <AuthoringTypographyHeading level={5}>
              {i18n.t("admin.typography.preview.h5")}
            </AuthoringTypographyHeading>
            <AuthoringTypographyText>
              {i18n.t("admin.typography.preview.body")}{" "}
              <AuthoringTypographyLink
                href="#"
                onClick={(e) => e.preventDefault()}
              >
                {i18n.t("admin.typography.preview.link")}
              </AuthoringTypographyLink>{" "}
              <AuthoringTypographyCode variant="inline">
                {i18n.t("admin.typography.preview.code")}
              </AuthoringTypographyCode>
              .
            </AuthoringTypographyText>
            <AuthoringTypographyText variant="bodySmall">
              {i18n.t("admin.typography.preview.body-small")}
            </AuthoringTypographyText>
            <AuthoringTypographyQuote>
              {i18n.t("admin.typography.preview.blockquote")}
            </AuthoringTypographyQuote>
            <AuthoringTypographyCode variant="block">
              {i18n.t("admin.typography.preview.body.code-block")}
            </AuthoringTypographyCode>
          </Stack>
        </AuthoringColorPreviewSample>
      </AuthoringColorPreview>
    </Stack>
  );
}
