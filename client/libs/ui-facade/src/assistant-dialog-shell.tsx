// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { Box, Grid, Group, Stack } from "@mantine/core";
import { type ReactNode, type RefObject, useEffect, useRef } from "react";

import { Button } from "./button";
import { Divider } from "./divider";
import { DialogFooterActions, Modal } from "./modal";
import { SettingsNotice } from "./settings/status";
import { Stepper, StepperStep } from "./stepper";
import { ThemedImg } from "./themed-img";
import { MyoxusText, MyoxusTitle } from "./typography";

export interface AssistantDialogStep {
  id: string;
  label: ReactNode;
  description?: ReactNode;
  disabled?: boolean;
}

export interface AssistantDialogArtwork {
  lightSrc: string;
  darkSrc?: string;
  alt?: string;
}

export interface AssistantDialogErrorState {
  title?: ReactNode;
  message: ReactNode;
  retryLabel?: ReactNode;
  onRetry?: () => void;
}

export interface AssistantDialogCompletionState {
  title: ReactNode;
  description?: ReactNode;
  artwork?: AssistantDialogArtwork;
  details?: ReactNode;
  primaryAction?: {
    label: ReactNode;
    onClick: () => void;
    testId?: string;
  };
  secondaryAction?: {
    label: ReactNode;
    onClick: () => void;
    testId?: string;
  };
}

export interface AssistantDialogShellProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  subtitle?: ReactNode;
  steps: readonly AssistantDialogStep[];
  activeStep: number;
  stepperAriaLabel: string;
  interactiveSteps?: boolean;
  onStepChange?: (stepIndex: number) => void;
  /** Optional subtle themeable header artwork (fluid rem-sized, never crowds inputs). */
  headerArtwork?: AssistantDialogArtwork;
  /** Primary step content (left column when `aside` is provided). */
  main: ReactNode;
  /** Optional live companion rail (availability, preview, or live summary). */
  aside?: ReactNode;
  /** Optional inline recoverable error state; retains all user answers. */
  error?: AssistantDialogErrorState | null;
  /** Optional calm completion view replacing the form once submitted. */
  completion?: AssistantDialogCompletionState | null;
  /** Locks closing and disables navigation while submitting. */
  busy?: boolean;
  /** Footer controls rendered in standard desktop order. */
  backLabel?: ReactNode;
  onBack?: () => void;
  cancelLabel?: ReactNode;
  onCancel?: () => void;
  primaryLabel: ReactNode;
  onPrimary: () => void;
  primaryDisabled?: boolean;
  primaryLoading?: boolean;
  primaryTestId?: string;
  footerStart?: ReactNode;
  testId?: string;
  returnFocus?: boolean;
  returnFocusRef?: RefObject<HTMLElement | null>;
}

/**
 * Product-neutral multi-step desktop assistant shell built on Mantine `Modal`,
 * `Stepper`, responsive 2-column `Grid`, themeable artwork, and consistent
 * footer / error / completion states.
 */
export function AssistantDialogShell({
  open,
  onOpenChange,
  title,
  subtitle,
  steps,
  activeStep,
  stepperAriaLabel,
  interactiveSteps = false,
  onStepChange,
  headerArtwork,
  main,
  aside,
  error,
  completion,
  busy = false,
  backLabel,
  onBack,
  cancelLabel,
  onCancel,
  primaryLabel,
  onPrimary,
  primaryDisabled = false,
  primaryLoading = false,
  primaryTestId,
  footerStart,
  testId = "assistant-dialog-shell",
  returnFocus,
  returnFocusRef,
}: AssistantDialogShellProps) {
  const scrollBodyRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (scrollBodyRef.current) {
      scrollBodyRef.current.scrollTop = 0;
    }
  }, [activeStep]);

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen && busy) return;
    onOpenChange(nextOpen);
  };

  return (
    <Modal
      open={open}
      scrollable={false}
      persistent={busy}
      withoutCloseButton={busy}
      onOpenChange={handleOpenChange}
      title={title}
      description={subtitle}
      width="min(74rem, calc(100vw - 3rem))"
      returnFocus={returnFocus}
      returnFocusRef={returnFocusRef}
      contentOptions={{ "data-testid": testId }}
    >
      {completion ? (
        <Stack
          align="center"
          gap="md"
          py="md"
          data-testid="assistant-dialog-completion"
          data-myoxus-ui-role="assistant-dialog-completion"
        >
          {completion.artwork ? (
            <Box maw="14rem" w="100%">
              <ThemedImg
                fluid
                alt={completion.artwork.alt ?? ""}
                lightSrc={completion.artwork.lightSrc}
                darkSrc={completion.artwork.darkSrc}
              />
            </Box>
          ) : null}
          <Stack align="center" gap="xs" maw="36rem">
            <MyoxusTitle order={2} ta="center">
              {completion.title}
            </MyoxusTitle>
            {completion.description ? (
              <MyoxusText tone="secondary" ta="center">
                {completion.description}
              </MyoxusText>
            ) : null}
          </Stack>
          {completion.details ? (
            <Box w="100%" maw="36rem">
              {completion.details}
            </Box>
          ) : null}
          {completion.primaryAction || completion.secondaryAction ? (
            <Group justify="center" gap="sm" wrap="wrap" pt="xs">
              {completion.secondaryAction ? (
                <Button
                  variant="secondary"
                  onClick={completion.secondaryAction.onClick}
                  data-testid={completion.secondaryAction.testId}
                >
                  {completion.secondaryAction.label}
                </Button>
              ) : null}
              {completion.primaryAction ? (
                <Button
                  variant="primary"
                  onClick={completion.primaryAction.onClick}
                  data-testid={completion.primaryAction.testId}
                >
                  {completion.primaryAction.label}
                </Button>
              ) : null}
            </Group>
          ) : null}
        </Stack>
      ) : (
        <Stack
          gap="md"
          style={{
            display: "flex",
            flexDirection: "column",
            maxHeight: "min(42rem, calc(90vh - 11.5rem))",
            minHeight: 0,
          }}
          data-myoxus-ui-role="assistant-dialog-body"
        >
          {steps.length > 0 ? (
            <Group
              align="center"
              justify="space-between"
              gap="lg"
              wrap="nowrap"
              pb="xs"
              style={{ flexShrink: 0 }}
              data-myoxus-ui-role="assistant-dialog-stepper-row"
            >
              <Box flex={1} miw={0}>
                <Stepper
                  active={activeStep}
                  ariaLabel={stepperAriaLabel}
                  interactive={interactiveSteps && !busy}
                  onStepChange={onStepChange}
                  uiRole="assistant-dialog-stepper"
                >
                  {steps.map((step) => (
                    <StepperStep
                      key={step.id}
                      label={step.label}
                      description={step.description}
                      disabled={step.disabled || busy}
                    />
                  ))}
                </Stepper>
              </Box>
              {headerArtwork ? (
                <Box
                  maw="4.75rem"
                  w="100%"
                  style={{ flexShrink: 0 }}
                  data-myoxus-ui-role="assistant-dialog-artwork"
                >
                  <ThemedImg
                    fluid
                    alt={headerArtwork.alt ?? ""}
                    lightSrc={headerArtwork.lightSrc}
                    darkSrc={headerArtwork.darkSrc}
                  />
                </Box>
              ) : null}
            </Group>
          ) : null}

          {error ? (
            <Box style={{ flexShrink: 0 }}>
              <SettingsNotice
                tone="error"
                role="alert"
                title={error.title}
                data-testid="assistant-dialog-error"
              >
                <Group
                  justify="space-between"
                  align="center"
                  gap="sm"
                  wrap="wrap"
                >
                  <MyoxusText component="span" tone="primary">
                    {error.message}
                  </MyoxusText>
                  {error.onRetry && error.retryLabel ? (
                    <Button
                      size="compact"
                      variant="secondary"
                      disabled={busy}
                      onClick={error.onRetry}
                      data-testid="assistant-dialog-error-retry"
                    >
                      {error.retryLabel}
                    </Button>
                  ) : null}
                </Group>
              </SettingsNotice>
            </Box>
          ) : null}

          <Divider space="none" />

          <Box
            ref={scrollBodyRef}
            miw={0}
            style={{
              flex: "1 1 auto",
              minHeight: 0,
              overflowY: "auto",
              paddingInlineEnd: "0.25rem",
            }}
          >
            {aside ? (
              <Grid
                gap="lg"
                align="flex-start"
                data-myoxus-ui-role="assistant-dialog-columns"
              >
                <Grid.Col span={{ base: 12, md: 6 }}>
                  <Box miw={0} data-myoxus-ui-role="assistant-dialog-main">
                    {main}
                  </Box>
                </Grid.Col>
                <Grid.Col span={{ base: 12, md: 6 }}>
                  <Box miw={0} data-myoxus-ui-role="assistant-dialog-aside">
                    {aside}
                  </Box>
                </Grid.Col>
              </Grid>
            ) : (
              <Box miw={0} data-myoxus-ui-role="assistant-dialog-main">
                {main}
              </Box>
            )}
          </Box>

          <Stack gap="sm" style={{ flexShrink: 0 }}>
            <Divider space="none" />
            <Group
              justify="space-between"
              align="center"
              gap="sm"
              wrap="wrap"
              data-myoxus-ui-role="assistant-dialog-footer"
            >
              <Box miw={0}>{footerStart}</Box>
              <DialogFooterActions>
                {onBack && backLabel ? (
                  <Button
                    variant="secondary"
                    disabled={busy}
                    onClick={onBack}
                    data-testid="assistant-dialog-back"
                  >
                    {backLabel}
                  </Button>
                ) : null}
                {onCancel && cancelLabel ? (
                  <Button
                    variant="plain"
                    disabled={busy}
                    onClick={onCancel}
                    data-testid="assistant-dialog-cancel"
                  >
                    {cancelLabel}
                  </Button>
                ) : null}
                <Button
                  variant="primary"
                  disabled={primaryDisabled || busy}
                  loading={primaryLoading || busy}
                  onClick={onPrimary}
                  data-testid={primaryTestId ?? "assistant-dialog-primary"}
                >
                  {primaryLabel}
                </Button>
              </DialogFooterActions>
            </Group>
          </Stack>
        </Stack>
      )}
    </Modal>
  );
}
