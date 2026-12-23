/**
 * Step 5: Setup Complete
 *
 * Final step: confirms server readback before offering dashboard navigation
 * and a clean, full-document exit link to the canonical Web root (`/`).
 * Sets `system.setupCompleted = true` in the background.
 *
 * Admin stays strictly decoupled from Web dialog internals: `Open Myoxus`
 * performs a plain full-document navigation to the subpath-safe Web root
 * without query parameters or SPA router state.
 */
import { useI18n } from "@myoxus/i18n";
import { CheckIcon, ExternalLinkIcon } from "@myoxus/icons/react";
import { ROUTES } from "@myoxus/routes";
import {
  Button,
  InlineLink,
  OnboardingActions,
  OnboardingCompleteIcon,
  OnboardingStep,
  OnboardingStepHeader,
  SettingsNotice,
  SettingsSectionDescription,
  SettingsSectionHeading,
} from "@myoxus/ui-facade";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";

import { useAdminUpdateConfig } from "../../../hooks/use-admin-update-config";
import { useServerSetupStatus } from "../../../hooks/use-server-setup-status";

/**
 * Resolves the canonical Browser Web root URL safely for root (`/`) and
 * subpath (`MYOXUS_FRONTEND_BASE_PATH`, e.g. `/myoxus`) deployments without
 * coupling Admin to Web routes or query strings.
 */
export function resolveWebRootUrl(
  subPath: string | undefined = globalThis.environment?.subPath,
  pathname: string = typeof window !== "undefined"
    ? window.location.pathname
    : "",
): string {
  const normalizedSubPath = (subPath ?? "")
    .trim()
    .replace(/\/+$/, "")
    .replace(/\/adminfrontend$/, "");
  if (
    normalizedSubPath.startsWith("/") &&
    !normalizedSubPath.startsWith("//")
  ) {
    return `${normalizedSubPath}/`;
  }
  const adminIndex = pathname.indexOf(ROUTES.admin.index);
  if (adminIndex > 0) {
    const prefix = pathname.slice(0, adminIndex).replace(/\/+$/, "");
    if (prefix.startsWith("/") && !prefix.startsWith("//")) {
      return `${prefix}/`;
    }
  }
  return "/";
}

export function CompleteStep() {
  const i18n = useI18n();
  const navigate = useNavigate();
  const [completed, setCompleted] = useState(false);
  const [completionError, setCompletionError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const persisted = useRef(false);
  const { mutate: updateConfig } = useAdminUpdateConfig();
  const { refetch: refetchSetupStatus } = useServerSetupStatus();
  const persistErrorMessage = i18n.t(
    "admin.configWizard.complete.error.persist",
  );
  const verifyErrorMessage = i18n.t("admin.configWizard.complete.error.verify");
  const webRootUrl = resolveWebRootUrl();

  useEffect(() => {
    let cancelled = false;
    const markSetupComplete = async () => {
      let persistenceConfirmed = persisted.current;
      setCompletionError(null);
      try {
        if (!persistenceConfirmed) {
          await updateConfig({
            module: "system",
            key: "setupCompleted",
            value: true,
          });
          persisted.current = true;
          persistenceConfirmed = true;
        }
        const status = await refetchSetupStatus();
        if (status?.setupCompleted !== true) {
          throw new Error("setup completion was not confirmed");
        }
        if (cancelled) return;
        setCompletionError(null);
        setCompleted(true);
      } catch (err) {
        if (cancelled) return;
        setCompletionError(
          persistenceConfirmed ? verifyErrorMessage : persistErrorMessage,
        );
        console.error("config_wizard.setup_completion_failed", err);
      }
    };

    void markSetupComplete();
    return () => {
      cancelled = true;
    };
  }, [
    attempt,
    persistErrorMessage,
    refetchSetupStatus,
    updateConfig,
    verifyErrorMessage,
  ]);

  return (
    <OnboardingStep centered compact>
      {completed && (
        <OnboardingCompleteIcon>
          <CheckIcon size="var(--mantine-spacing-xl)" aria-hidden="true" />
        </OnboardingCompleteIcon>
      )}
      <OnboardingStepHeader>
        <SettingsSectionHeading level={2}>
          {completed
            ? i18n.t("admin.configWizard.complete.title")
            : i18n.t("admin.configWizard.step.complete")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {completed
            ? i18n.t("admin.configWizard.complete.description")
            : completionError
              ? ""
              : i18n.t("common.saving")}
        </SettingsSectionDescription>
      </OnboardingStepHeader>

      {completionError ? (
        <SettingsNotice tone="error" data-testid="setup-completion-error">
          {completionError}
          <Button variant="secondary" onClick={() => setAttempt((n) => n + 1)}>
            {i18n.t("admin.error.retry")}
          </Button>
        </SettingsNotice>
      ) : null}

      {completed && (
        <OnboardingActions justify="center">
          <Button
            variant="primary"
            onClick={() => navigate(ROUTES.admin.dashboard)}
          >
            {i18n.t("admin.configWizard.complete.goToDashboard")}
          </Button>
          <InlineLink
            href={webRootUrl}
            data-testid="config-wizard-open-myoxus-link"
            prefix={<ExternalLinkIcon size={16} aria-hidden="true" />}
          >
            {i18n.t("admin.configWizard.complete.openMyoxus")}
          </InlineLink>
        </OnboardingActions>
      )}
    </OnboardingStep>
  );
}
