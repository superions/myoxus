/**
 * Reusable Save/Cancel button block for config pages.
 *
 * Uses `SettingsStickyActionBar` so clean forms stay quiet and dirty forms
 * elevate into a flow-local sticky Mantine `Paper` bar inside the page scroll
 * viewport without portal or z-index collisions.
 */
import { useI18n } from "@myoxus/i18n";
import { Button, SettingsStickyActionBar, StatusDot } from "@myoxus/ui-facade";
import type { JSX } from "react";

export type ConfigPageSaveButtonsProps = {
  dirty: boolean;
  hasFieldError: boolean;
  saving: boolean;
  hasSavedOverride?: boolean;
  restoring?: boolean;
  /** Pin as an elevated sticky bar while dirty (defaults to true). */
  sticky?: boolean;
  "aria-label"?: string;
  onSave: () => void | Promise<void>;
  onReset: () => void;
  onRestoreBaseline?: () => void | Promise<void>;
};

export function ConfigPageSaveButtons({
  dirty,
  hasFieldError,
  saving,
  hasSavedOverride = false,
  restoring = false,
  sticky = true,
  "aria-label": ariaLabel,
  onSave,
  onReset,
  onRestoreBaseline,
}: ConfigPageSaveButtonsProps): JSX.Element {
  const i18n = useI18n();

  return (
    <SettingsStickyActionBar
      fullSpan
      elevated={sticky && dirty}
      aria-label={ariaLabel}
      data-myoxus-ui-role="config-page-save-actions"
      status={
        dirty ? (
          <StatusDot
            tone="warning"
            label={i18n.t("admin.state.unsaved-changes")}
          />
        ) : undefined
      }
    >
      {hasSavedOverride && onRestoreBaseline ? (
        <Button
          type="button"
          variant="secondary"
          onClick={onRestoreBaseline}
          disabled={saving || restoring || dirty}
        >
          {restoring
            ? i18n.t("admin.common.loading")
            : i18n.t("admin.config.restore_baseline")}
        </Button>
      ) : null}
      {dirty ? (
        <Button
          type="button"
          variant="secondary"
          onClick={onReset}
          disabled={saving}
        >
          {i18n.t("admin.common.cancel")}
        </Button>
      ) : null}
      <Button
        type="button"
        variant="primary"
        onClick={onSave}
        disabled={!dirty || hasFieldError || saving}
      >
        {saving ? i18n.t("admin.common.loading") : i18n.t("admin.common.save")}
      </Button>
    </SettingsStickyActionBar>
  );
}
