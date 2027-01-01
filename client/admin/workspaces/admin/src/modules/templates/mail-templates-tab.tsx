/**
 * `Admin → Vorlagen → E-Mail` (`UT10-07`).
 *
 * Thin scope-bound wrapper around the shared `SlotOverridesPanel` primitives
 * adding live Mail preview (`previewMailTemplateSlot`) and live test-email
 * dispatch (`sendMailTemplateSlotTest`).
 */
import { TemplateSlotScope } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useCallback } from "react";

import {
  usePreviewMailTemplateSlotMutation,
  useSendMailTemplateSlotTestMutation,
} from "./slot-overrides/api";
import type { SlotPreviewOutput } from "./slot-overrides/slot-override-drawer";
import { SlotOverridesPanel } from "./slot-overrides/slot-overrides-panel";

export function MailTemplatesTab() {
  const i18n = useI18n();
  const previewMutation = usePreviewMailTemplateSlotMutation();
  const sendTestMutation = useSendMailTemplateSlotTestMutation();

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
      const result = response.admin.previewMailTemplateSlot;
      return {
        valid: result.valid,
        error: result.error,
        subject: result.subject,
        html: result.html,
        text: result.text,
      };
    },
    [previewMutation],
  );

  const handleSendTest = useCallback(
    async (
      slotPath: string,
      draftContent: string | null,
      locale: string | null,
    ): Promise<void> => {
      await sendTestMutation.trigger({
        slotPath,
        draftContent,
        locale,
      });
    },
    [sendTestMutation],
  );

  return (
    <SlotOverridesPanel
      scope={TemplateSlotScope.MAIL}
      title={i18n.t("admin.templates.mail.title")}
      description={i18n.t("admin.templates.mail.description")}
      testIdPrefix="mail-templates"
      onPreview={handlePreview}
      onSendTest={handleSendTest}
    />
  );
}
