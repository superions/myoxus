// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { MyoxusSegmentedControl } from "./index";
import { MyoxusUIProvider } from "./provider";

describe("MyoxusSegmentedControl", () => {
  afterEach(cleanup);

  test("inline layout renders intrinsically without fullWidth or maxWidth clamping", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <MyoxusSegmentedControl
          layout="inline"
          aria-label="Database scope"
          testId="db-scope"
          value="all"
          data={[
            { value: "all", label: "All" },
            { value: "mine", label: "My databases" },
            { value: "shared", label: "Shared with me" },
            { value: "templates", label: "Templates" },
          ]}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    const root = screen.getByTestId("db-scope");
    expect(root.dataset.myoxusUiRole).toBe("inline-segmented-control");
    expect(root.dataset.fullWidth).toBeUndefined();
    expect(root.style.width).toBe("");
    expect(root.style.maxWidth).toBe("");

    fireEvent.click(screen.getByText("Shared with me"));
    expect(onChange).toHaveBeenCalledWith("shared");
  });

  test("default settings layout retains fullWidth and settings maxWidth constraint", () => {
    render(
      <MyoxusUIProvider>
        <MyoxusSegmentedControl
          aria-label="Theme mode"
          testId="theme-mode"
          value="light"
          data={[
            { value: "light", label: "Light" },
            { value: "dark", label: "Dark" },
          ]}
          onChange={() => {}}
        />
      </MyoxusUIProvider>,
    );

    const root = screen.getByTestId("theme-mode");
    expect(root.dataset.myoxusUiRole).toBe("settings-segmented-control");
    expect(root.dataset.fullWidth).toBe("true");
    expect(root.style.width).toBe("100%");
    expect(root.style.maxWidth).not.toBe("");
  });
});
