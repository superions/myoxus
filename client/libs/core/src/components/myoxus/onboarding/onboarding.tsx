import { useI18n } from "@myoxus/i18n";
import {
  BrandAssetImage,
  Button,
  OnboardingActions,
  OnboardingChip,
  OnboardingDescription,
  OnboardingFooter,
  OnboardingFormBody,
  OnboardingFormCard,
  OnboardingLogoSlot,
  OnboardingMain,
  OnboardingProgressBars,
  OnboardingProgressItem,
  OnboardingProgressList,
  OnboardingRule,
  OnboardingShell,
  OnboardingSideCard,
  OnboardingSideCopy,
  OnboardingStep,
  OnboardingStepContent,
  OnboardingStepHeader,
  OnboardingTitle,
} from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

interface OnboardingProps {
  onOpenApp?: () => Promise<void> | void;
}

export const Onboarding = ({ onOpenApp }: OnboardingProps) => {
  const t = useI18n();
  const [current, setCurrent] = useState(0);
  const [opening, setOpening] = useState(false);
  const [failed, setFailed] = useState(false);
  const onboardingSteps = [
    {
      title: t["com.myoxus.onboarding.getting-started.step2.title"](),
      description: t["com.myoxus.onboarding.getting-started.step2.list-1"](),
      detail: t["com.myoxus.onboarding.getting-started.step2.list-2"](),
    },
    {
      title: t["com.myoxus.onboarding.getting-started.step3.title"](),
      description: t["com.myoxus.onboarding.getting-started.step3.body"](),
      detail: t["com.myoxus.onboarding.getting-started.step3.todo.browse"](),
    },
    {
      title: t["com.myoxus.onboarding.getting-started.step5.title"](),
      description: t["com.myoxus.onboarding.getting-started.step5.body"](),
      detail: t["com.myoxus.onboarding.getting-started.step5.bullet.caldav"](),
    },
    {
      title: t["com.myoxus.onboarding.getting-started.step1.title"](),
      description: t["com.myoxus.onboarding.getting-started.step1.body"](),
      detail: t["com.myoxus.onboarding.getting-started.step1.todo.language"](),
    },
  ];
  const step = onboardingSteps[current];
  const isFirst = current === 0;
  const isLast = current === onboardingSteps.length - 1;
  const currentLabel = t["com.myoxus.common.step-progress"]({
    current: String(current + 1),
    total: String(onboardingSteps.length),
  });

  const handleBack = useCallback(() => {
    setFailed(false);
    setCurrent((value) => Math.max(value - 1, 0));
  }, []);

  const handleNext = useCallback(() => {
    setCurrent((value) => Math.min(value + 1, onboardingSteps.length - 1));
  }, [onboardingSteps.length]);

  const handleOpenApp = async () => {
    if (opening) return;
    setOpening(true);
    setFailed(false);
    try {
      if (onOpenApp) await onOpenApp();
      else globalThis.location.assign("/");
    } catch {
      setFailed(true);
      setOpening(false);
    }
  };

  return (
    <OnboardingMain>
      <OnboardingShell>
        <OnboardingSideCard>
          <OnboardingLogoSlot>
            <BrandAssetImage
              slot="productMark"
              alt="Myoxus"
              fallback={<OnboardingChip>Myoxus</OnboardingChip>}
            />
          </OnboardingLogoSlot>
          <OnboardingRule />
          <OnboardingSideCopy>
            <OnboardingTitle>
              {t["com.myoxus.onboarding.welcome.title"]()}
            </OnboardingTitle>
            <OnboardingDescription>
              {t["com.myoxus.onboarding.getting-started.subtitle"]()}
            </OnboardingDescription>
          </OnboardingSideCopy>
          <OnboardingProgressList label={currentLabel}>
            {onboardingSteps.map((item, index) => (
              <OnboardingProgressItem
                key={index}
                marker={index + 1}
                active={index === current}
                complete={index < current}
              >
                {item.title}
              </OnboardingProgressItem>
            ))}
          </OnboardingProgressList>
        </OnboardingSideCard>

        <OnboardingFormCard>
          <OnboardingFormBody>
            <OnboardingStep data-myoxus-ui-role="electron-onboarding-step">
              <OnboardingChip>{currentLabel}</OnboardingChip>
              <OnboardingStepHeader>
                <OnboardingTitle variant="hero">{step.title}</OnboardingTitle>
                <OnboardingDescription variant="hero">
                  {step.description}
                </OnboardingDescription>
              </OnboardingStepHeader>
              <OnboardingStepContent>
                <OnboardingDescription>{step.detail}</OnboardingDescription>
                {failed && (
                  <div role="alert">
                    {t["com.myoxus.common.operation-failed"]()}
                  </div>
                )}
              </OnboardingStepContent>
            </OnboardingStep>
          </OnboardingFormBody>

          <OnboardingFooter bordered>
            <OnboardingProgressBars
              count={onboardingSteps.length}
              current={current}
              label={currentLabel}
            />
            <OnboardingActions data-myoxus-ui-role="electron-onboarding-actions">
              {!isFirst ? (
                <Button
                  type="button"
                  variant="secondary"
                  disabled={opening}
                  onClick={handleBack}
                >
                  {t["common.back"]()}
                </Button>
              ) : null}
              <Button
                type="button"
                variant="primary"
                disabled={opening}
                loading={opening}
                onClick={isLast ? handleOpenApp : handleNext}
              >
                {failed
                  ? t.Retry()
                  : isLast
                    ? t["com.myoxus.auth.open.myoxus"]()
                    : t["common.next"]()}
              </Button>
            </OnboardingActions>
          </OnboardingFooter>
        </OnboardingFormCard>
      </OnboardingShell>
    </OnboardingMain>
  );
};
