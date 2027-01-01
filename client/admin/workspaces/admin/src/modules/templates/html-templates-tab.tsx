/**
 * `Admin → Vorlagen → HTML-Seiten` (`UT10-08`).
 *
 * Thin scope-bound wrapper around the shared `SlotOverridesPanel` primitives
 * exposing only standard page design slots (`public_page`, `workspace_page`,
 * `private_page`, `rsvp_page`, `social_card`, `assets/public.css`, standard-page
 * `i18n/*.json`) while OAuth, security, and JS runtime assets stay immutable.
 */
import { TemplateSlotScope } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { SettingsNotice } from "@myoxus/ui-facade";
import { useCallback } from "react";

import { usePreviewHtmlTemplateSlotMutation } from "./slot-overrides/api";
import type { SlotPreviewOutput } from "./slot-overrides/slot-override-drawer";
import { SlotOverridesPanel } from "./slot-overrides/slot-overrides-panel";

export function HtmlTemplatesTab() {
  const i18n = useI18n();
  const previewMutation = usePreviewHtmlTemplateSlotMutation();

  const handlePreview = useCallback(
    async (
      slotPath: string,
      draftContent: string | null,
      locale: string | null,
    ): Promise<SlotPreviewOutput> => {
      const response = await previewMutation.trigger({
        slotPath,
        draftContent,
        locale,
      });
      const result = response.admin.previewHtmlTemplateSlot;
      return {
        valid: result.valid,
        error: result.error,
        html: result.html,
        contentType: result.contentType,
      };
    },
    [previewMutation],
  );

  return (
    <SlotOverridesPanel
      scope={TemplateSlotScope.HTML}
      title={i18n.t("admin.templates.html.title")}
      description={i18n.t("admin.templates.html.description")}
      introNotice={
        <SettingsNotice
          tone="info"
          title={i18n.t("admin.templates.html.scope-notice-title")}
          data-testid="html-templates-scope-notice"
        >
          {i18n.t("admin.templates.html.scope-notice-description")}
        </SettingsNotice>
      }
      testIdPrefix="html-templates"
      onPreview={handlePreview}
    />
  );
}
