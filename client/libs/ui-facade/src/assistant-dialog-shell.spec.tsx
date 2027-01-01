// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { AssistantDialogShell } from "./assistant-dialog-shell";
import { MyoxusUIProvider } from "./provider";

const originalMatchMedia = window.matchMedia;

function setViewportMatch(matches: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      addEventListener: vi.fn(),
      addListener: vi.fn(),
      dispatchEvent: vi.fn(),
      matches,
      media: query,
      onchange: null,
      removeEventListener: vi.fn(),
      removeListener: vi.fn(),
    })),
    writable: true,
  });
}

const STEPS = [
  { id: "step-1", label: "Schedule & Availability" },
  { id: "step-2", label: "Protocol & Confirmation" },
];

describe("AssistantDialogShell", () => {
  beforeEach(() => {
    setViewportMatch(false);
  });

  afterEach(() => {
    cleanup();
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: originalMatchMedia,
      writable: true,
    });
  });

  test("renders 2-column step content, stepper, and fires Back / Next / Cancel callbacks", async () => {
    const user = userEvent.setup();
    const onBack = vi.fn();
    const onCancel = vi.fn();
    const onPrimary = vi.fn();
    const onStepChange = vi.fn();

    render(
      <MyoxusUIProvider>
        <AssistantDialogShell
          open
          onOpenChange={vi.fn()}
          title="Schedule meeting"
          steps={STEPS}
          activeStep={1}
          stepperAriaLabel="Assistant steps"
          interactiveSteps
          onStepChange={onStepChange}
          main={<div data-testid="main-slot">Main form</div>}
          aside={<div data-testid="aside-slot">Live summary</div>}
          backLabel="Back"
          onBack={onBack}
          cancelLabel="Cancel"
          onCancel={onCancel}
          primaryLabel="Confirm"
          onPrimary={onPrimary}
        />
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("main-slot").textContent).toBe("Main form");
    expect(screen.getByTestId("aside-slot").textContent).toBe("Live summary");
    expect(screen.getByText("Schedule & Availability")).not.toBeNull();
    expect(screen.getByText("Protocol & Confirmation")).not.toBeNull();

    await user.click(screen.getByTestId("assistant-dialog-back"));
    expect(onBack).toHaveBeenCalledTimes(1);

    await user.click(screen.getByTestId("assistant-dialog-primary"));
    expect(onPrimary).toHaveBeenCalledTimes(1);

    await user.click(screen.getByTestId("assistant-dialog-cancel"));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  test("locks dismissal and navigation while busy", async () => {
    const user = userEvent.setup();
    const onOpenChange = vi.fn();
    const onBack = vi.fn();
    const onPrimary = vi.fn();

    render(
      <MyoxusUIProvider>
        <AssistantDialogShell
          open
          busy
          onOpenChange={onOpenChange}
          title="Schedule meeting"
          steps={STEPS}
          activeStep={1}
          stepperAriaLabel="Assistant steps"
          main={<div>Main form</div>}
          backLabel="Back"
          onBack={onBack}
          cancelLabel="Cancel"
          onCancel={vi.fn()}
          primaryLabel="Confirm"
          onPrimary={onPrimary}
        />
      </MyoxusUIProvider>,
    );

    expect(
      (screen.getByTestId("assistant-dialog-back") as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    expect(
      (screen.getByTestId("assistant-dialog-cancel") as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    expect(
      (screen.getByTestId("assistant-dialog-primary") as HTMLButtonElement)
        .disabled,
    ).toBe(true);

    await user.keyboard("{Escape}");
    expect(onOpenChange).not.toHaveBeenCalled();
  });

  test("renders recoverable error banner with retry while preserving form content", async () => {
    const user = userEvent.setup();
    const onRetry = vi.fn();

    render(
      <MyoxusUIProvider>
        <AssistantDialogShell
          open
          onOpenChange={vi.fn()}
          title="Schedule meeting"
          steps={STEPS}
          activeStep={1}
          stepperAriaLabel="Assistant steps"
          main={<div data-testid="preserved-form">Answers retained</div>}
          error={{
            title: "Could not save",
            message: "Network temporarily unavailable",
            retryLabel: "Retry",
            onRetry,
          }}
          primaryLabel="Confirm"
          onPrimary={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("assistant-dialog-error")).not.toBeNull();
    expect(screen.getByText("Network temporarily unavailable")).not.toBeNull();
    expect(screen.getByTestId("preserved-form").textContent).toBe(
      "Answers retained",
    );

    await user.click(screen.getByTestId("assistant-dialog-error-retry"));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  test("renders completion view replacing step content and runs primary/secondary actions", async () => {
    const user = userEvent.setup();
    const onOpenProtocol = vi.fn();
    const onDone = vi.fn();

    render(
      <MyoxusUIProvider>
        <AssistantDialogShell
          open
          onOpenChange={vi.fn()}
          title="Schedule meeting"
          steps={STEPS}
          activeStep={1}
          stepperAriaLabel="Assistant steps"
          main={<div data-testid="main-hidden">Should not render</div>}
          primaryLabel="Confirm"
          onPrimary={vi.fn()}
          completion={{
            title: "Meeting scheduled",
            description: "Your protocol is ready.",
            artwork: { lightSrc: "/artwork/assistant-all-set.svg" },
            primaryAction: {
              label: "Open protocol",
              onClick: onOpenProtocol,
              testId: "open-protocol-btn",
            },
            secondaryAction: {
              label: "Done",
              onClick: onDone,
              testId: "done-btn",
            },
          }}
        />
      </MyoxusUIProvider>,
    );

    expect(screen.queryByTestId("main-hidden")).toBeNull();
    expect(screen.getByTestId("assistant-dialog-completion")).not.toBeNull();
    expect(screen.getByText("Meeting scheduled")).not.toBeNull();

    await user.click(screen.getByTestId("open-protocol-btn"));
    expect(onOpenProtocol).toHaveBeenCalledTimes(1);

    await user.click(screen.getByTestId("done-btn"));
    expect(onDone).toHaveBeenCalledTimes(1);
  });
});
