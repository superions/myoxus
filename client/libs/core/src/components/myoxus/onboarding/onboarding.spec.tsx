/**
 * @vitest-environment happy-dom
 */
import { getOrCreateI18n, I18nextProvider } from "@myoxus/i18n";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { Onboarding } from "./onboarding";

vi.unmock("@myoxus/i18n");

function renderOnboarding(onOpenApp = vi.fn()) {
  render(
    <I18nextProvider i18n={getOrCreateI18n()}>
      <MyoxusUIProvider>
        <Onboarding onOpenApp={onOpenApp} />
      </MyoxusUIProvider>
    </I18nextProvider>,
  );
  return onOpenApp;
}

describe("Electron onboarding", () => {
  beforeEach(async () => {
    await getOrCreateI18n().changeLanguage("en");
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({
            appServerBranding: {
              productMark: { publicUrl: "/style/product-mark.svg" },
            },
          }),
          {
            headers: { "Content-Type": "application/json" },
            status: 200,
          },
        ),
      ),
    );
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  test("renders through shared onboarding facade roles", () => {
    renderOnboarding();

    expect(screen.getByText("Welcome to Myoxus")).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByText(
        "Type / on a blank line to discover all available block types",
      ),
    ).toBeInstanceOf(HTMLElement);
    expect(
      document.querySelector('[data-myoxus-ui-role="onboarding-main"]'),
    ).not.toBeNull();
    expect(
      document.querySelector(
        '[data-myoxus-ui-role="onboarding-shell:default"]',
      ),
    ).not.toBeNull();
    expect(
      document.querySelector(
        '[data-myoxus-ui-role="onboarding-progress-list"]',
      ),
    ).not.toBeNull();
    expect(
      document.querySelector(
        '[data-myoxus-ui-role="electron-onboarding-step"]',
      ),
    ).not.toBeNull();
  });

  test("uses facade actions for the tour flow and final open action", async () => {
    const onOpenApp = renderOnboarding(
      vi
        .fn()
        .mockRejectedValueOnce(new Error("offline"))
        .mockResolvedValue(undefined),
    );

    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(
      screen.getByText("Check which templates are available in your workspace"),
    ).toBeInstanceOf(HTMLElement);

    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(
      screen.getByText(
        "Type / on a blank line to discover all available block types",
      ),
    ).toBeInstanceOf(HTMLElement);

    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(screen.getByRole("button", { name: "Open Myoxus" })).toBeInstanceOf(
      HTMLButtonElement,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open Myoxus" }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "Operation failed",
    );
    const retry = screen.getByRole("button", { name: "Retry" });
    fireEvent.click(retry);
    fireEvent.click(retry);
    expect(onOpenApp).toHaveBeenCalledTimes(2);
  });
});
