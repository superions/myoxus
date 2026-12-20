// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  usePageFloatingAnchor,
  type FloatingRectSource,
} from "./page-floating-anchor";

function AnchorHarness({
  active,
  useVirtualReference = false,
  mountFloating = true,
  capture = false,
  onDismiss,
}: {
  active: boolean;
  useVirtualReference?: boolean;
  mountFloating?: boolean;
  capture?: boolean;
  onDismiss?: () => void;
}) {
  const [referenceEl, setReferenceEl] = useState<HTMLDivElement | null>(null);
  const [anchor, setAnchor] = useState<HTMLSpanElement | null>(null);
  const [floating, setFloating] = useState<HTMLDivElement | null>(null);

  const reference: FloatingRectSource | null = useVirtualReference
    ? { getBoundingClientRect: () => new DOMRect(10, 20, 40, 20) }
    : referenceEl;

  usePageFloatingAnchor({
    active,
    reference,
    anchor,
    floating: mountFloating ? floating : null,
    capture,
    onDismiss,
  });

  return (
    <div>
      <button
        type="button"
        data-testid="outside"
        onPointerDown={(event) => {
          if (capture) event.stopPropagation();
        }}
      >
        Outside
      </button>
      <div ref={setReferenceEl} data-testid="reference">
        Reference
      </div>
      <span ref={setAnchor} />
      {mountFloating ? (
        <div ref={setFloating} data-testid="floating">
          Floating
        </div>
      ) : null}
    </div>
  );
}

afterEach(() => {
  cleanup();
});

describe("usePageFloatingAnchor outside-click contract", () => {
  test("does not register pointerdown listeners when inactive or anchor-only", () => {
    const addSpy = vi.spyOn(document, "addEventListener");
    try {
      const inactive = render(
        <AnchorHarness active={false} onDismiss={vi.fn()} />,
      );
      const anchorOnly = render(<AnchorHarness active={true} />);

      const pointerDownAdds = addSpy.mock.calls.filter(
        ([type]) => type === "pointerdown",
      );
      expect(pointerDownAdds).toHaveLength(0);

      inactive.unmount();
      anchorOnly.unmount();
    } finally {
      addSpy.mockRestore();
    }
  });

  test("dismisses on outside clicks even when floating is null, while ignoring reference clicks", () => {
    const onDismiss = vi.fn();
    render(
      <AnchorHarness
        active={true}
        mountFloating={false}
        onDismiss={onDismiss}
      />,
    );

    fireEvent.pointerDown(screen.getByTestId("reference"));
    expect(onDismiss).not.toHaveBeenCalled();

    fireEvent.pointerDown(screen.getByTestId("outside"));
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  test("does not vacuously dismiss when neither reference element nor floating node is mounted", () => {
    const onDismiss = vi.fn();
    render(
      <AnchorHarness
        active={true}
        useVirtualReference={true}
        mountFloating={false}
        onDismiss={onDismiss}
      />,
    );

    fireEvent.pointerDown(screen.getByTestId("outside"));
    expect(onDismiss).not.toHaveBeenCalled();
  });

  test("supports capture-phase outside dismissal before target stopPropagation", () => {
    const onDismiss = vi.fn();
    render(
      <AnchorHarness active={true} capture={true} onDismiss={onDismiss} />,
    );

    fireEvent.pointerDown(screen.getByTestId("floating"));
    expect(onDismiss).not.toHaveBeenCalled();

    fireEvent.pointerDown(screen.getByTestId("outside"));
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });
});
