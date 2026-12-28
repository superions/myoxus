// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { type MouseEvent, type ReactElement, useState } from "react";
import { afterEach, describe, expect, test } from "vitest";

import { IconButton, MyoxusButton } from "./index";
import { MyoxusUIProvider } from "./provider";

function renderWithProvider(ui: ReactElement) {
  return render(<MyoxusUIProvider>{ui}</MyoxusUIProvider>);
}

describe("facade button accessible names", () => {
  afterEach(() => {
    cleanup();
  });

  test("keeps visible nested text as the accessible name instead of data-testid fallback", () => {
    renderWithProvider(
      <MyoxusButton data-testid="confirm-dialog-confirm">
        <span>Reindex</span>
      </MyoxusButton>,
    );

    expect(screen.getByRole("button", { name: "Reindex" })).not.toBeNull();
    expect(
      screen.queryByRole("button", { name: "confirm dialog confirm" }),
    ).toBeNull();
  });

  test("uses the test-id fallback only for icon-only buttons without visible text", () => {
    renderWithProvider(
      <MyoxusButton data-testid="workspace-menu">
        <span aria-hidden="true" />
      </MyoxusButton>,
    );

    expect(
      screen.getByRole("button", { name: "workspace menu" }),
    ).not.toBeNull();
  });

  test("overrides Mantine button variables with Myoxus semantic token pairs", () => {
    renderWithProvider(
      <MyoxusButton data-testid="plain-action" variant="plain">
        Create first
      </MyoxusButton>,
    );

    const button = screen.getByTestId("plain-action");

    expect(button.style.getPropertyValue("--button-color")).toContain(
      "--myoxus-sem-button-plain-fg",
    );
    expect(button.style.getPropertyValue("--button-color")).toContain(
      "--myoxus-link-color",
    );
    expect(button.style.getPropertyValue("--button-bg")).toBe("transparent");
    expect(button.style.getPropertyValue("--button-hover-color")).toContain(
      "--myoxus-sem-button-plain-fg",
    );
  });

  test("sets flush zero inline padding on link-variant buttons for table cells", () => {
    renderWithProvider(
      <MyoxusButton data-testid="link-action" variant="link">
        audit.event
      </MyoxusButton>,
    );

    const button = screen.getByTestId("link-action");
    expect(button.style.paddingInline).toMatch(/^0(?:px|rem)?$/);
  });

  test("disabled buttons use disabled token pairs instead of active primary chrome", () => {
    renderWithProvider(
      <MyoxusButton data-testid="disabled-action" variant="primary" disabled>
        Add
      </MyoxusButton>,
    );

    const button = screen.getByTestId("disabled-action");

    expect(button.style.getPropertyValue("--button-bg")).toContain(
      "--myoxus-sem-button-disabled-bg",
    );
    expect(button.style.getPropertyValue("--button-color")).toContain(
      "--myoxus-sem-button-disabled-fg",
    );
    expect(button.style.getPropertyValue("--button-color")).toContain(
      "--myoxus-text-secondary-color",
    );
    expect(button.style.getPropertyValue("--button-color")).not.toContain(
      "--myoxus-text-disable-color",
    );
    expect(button.style.cursor).toBe("not-allowed");
  });

  test("binds error and success buttons to dedicated resting and hover contrast tokens", () => {
    renderWithProvider(
      <>
        <MyoxusButton data-testid="error-action" variant="error">
          Delete
        </MyoxusButton>
        <MyoxusButton data-testid="success-action" variant="success">
          Confirm
        </MyoxusButton>
      </>,
    );

    const errorButton = screen.getByTestId("error-action");
    expect(errorButton.style.getPropertyValue("--button-color")).toContain(
      "--myoxus-sem-button-error-fg",
    );
    expect(errorButton.style.getPropertyValue("--button-hover")).toContain(
      "--myoxus-btn-destructive-hover-bg",
    );
    expect(
      errorButton.style.getPropertyValue("--button-hover-color"),
    ).toContain("--myoxus-btn-destructive-hover-fg");
    expect(errorButton.style.background).toBe("");
    expect(errorButton.style.color).toBe("");

    const successButton = screen.getByTestId("success-action");
    expect(successButton.style.getPropertyValue("--button-color")).toContain(
      "--myoxus-sem-button-success-fg",
    );
    expect(successButton.style.getPropertyValue("--button-hover")).toContain(
      "--myoxus-btn-success-hover-bg",
    );
    expect(
      successButton.style.getPropertyValue("--button-hover-color"),
    ).toContain("--myoxus-btn-success-hover-fg");
    expect(successButton.style.background).toBe("");
    expect(successButton.style.color).toBe("");
  });

  test("binds filled IconButton error and success variants through Mantine --ai-* hover variables", () => {
    renderWithProvider(
      <>
        <IconButton
          aria-label="Delete item"
          data-testid="icon-error"
          variant="danger"
        >
          <span aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="Confirm item"
          data-testid="icon-success"
          variant="success"
        >
          <span aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="Disabled delete"
          data-testid="icon-error-disabled"
          disabled
          variant="danger"
        >
          <span aria-hidden="true" />
        </IconButton>
      </>,
    );

    const errorIcon = screen.getByTestId("icon-error");
    expect(errorIcon.style.getPropertyValue("--ai-color")).toContain(
      "--myoxus-sem-button-error-fg",
    );
    expect(errorIcon.style.getPropertyValue("--ai-hover")).toContain(
      "--myoxus-btn-destructive-hover-bg",
    );
    expect(errorIcon.style.getPropertyValue("--ai-hover-color")).toContain(
      "--myoxus-btn-destructive-hover-fg",
    );
    expect(errorIcon.style.background).toBe("");
    expect(errorIcon.style.color).toBe("");

    const successIcon = screen.getByTestId("icon-success");
    expect(successIcon.style.getPropertyValue("--ai-color")).toContain(
      "--myoxus-sem-button-success-fg",
    );
    expect(successIcon.style.getPropertyValue("--ai-hover")).toContain(
      "--myoxus-btn-success-hover-bg",
    );
    expect(successIcon.style.getPropertyValue("--ai-hover-color")).toContain(
      "--myoxus-btn-success-hover-fg",
    );
    expect(successIcon.style.background).toBe("");
    expect(successIcon.style.color).toBe("");

    const disabledIcon = screen.getByTestId("icon-error-disabled");
    expect(disabledIcon.style.getPropertyValue("--ai-color")).not.toContain(
      "--myoxus-sem-button-error-fg",
    );
    expect(disabledIcon.style.getPropertyValue("--ai-hover")).not.toContain(
      "--myoxus-btn-destructive-hover-bg",
    );
    expect(disabledIcon.style.background).toBe("");
    expect(disabledIcon.style.color).toBe("");
  });

  test("plain IconButton drives resting and hover color through Mantine --ai-color variables instead of inline color", () => {
    render(
      <MyoxusUIProvider>
        <IconButton
          data-testid="icon-plain"
          variant="plain"
          aria-label="Focus mode"
          icon={<svg aria-hidden="true" />}
        />
      </MyoxusUIProvider>,
    );

    const plainIcon = screen.getByTestId("icon-plain");
    expect(plainIcon.style.color).toBe("");
    expect(plainIcon.style.getPropertyValue("--ai-color")).toContain(
      "--myoxus-icon-button-color",
    );
    expect(plainIcon.style.getPropertyValue("--ai-hover-color")).toContain(
      "--myoxus-icon-button-hover-color",
    );
  });

  test("tooltipOptions.disabled resets Mantine open state cleanly so pointer-click toggles do not pop back on blur", async () => {
    function ToggleButton() {
      const [reading, setReading] = useState(false);
      const [suppressed, setSuppressed] = useState(false);
      const onClick = (event: MouseEvent<HTMLButtonElement>) => {
        if (event.detail > 0) setSuppressed(true);
        setReading((prev) => !prev);
      };
      return (
        <IconButton
          data-testid="toggle-reading"
          tooltip={reading ? "Switch to editing" : "Switch to reading"}
          tooltipOptions={{ disabled: suppressed }}
          onClick={onClick}
          onPointerLeave={() => setSuppressed(false)}
          onBlur={() => setSuppressed(false)}
        >
          <span aria-hidden="true" />
        </IconButton>
      );
    }

    renderWithProvider(<ToggleButton />);
    const button = screen.getByTestId("toggle-reading");

    // Hover opens the tooltip.
    fireEvent.mouseEnter(button);
    await screen.findByText("Switch to reading");

    // Pointer click (detail > 0) suppresses and resets tooltip immediately.
    fireEvent.click(button, { detail: 1 });
    await waitFor(() => {
      expect(screen.queryByText("Switch to editing")).toBeNull();
      expect(screen.queryByText("Switch to reading")).toBeNull();
    });

    // Blur while pointer did not leave must NOT pop the tooltip back open.
    fireEvent.blur(button);
    expect(screen.queryByText("Switch to editing")).toBeNull();

    // Pointer leave then re-hover restores normal hover tooltip behavior.
    fireEvent.pointerLeave(button);
    fireEvent.mouseLeave(button);
    fireEvent.mouseEnter(button);
    await screen.findByText("Switch to editing");
  });
});
