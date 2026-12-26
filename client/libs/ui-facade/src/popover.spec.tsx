// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { LocalizedDateInput } from "./date-picker";
import {
  ColorInput,
  Popover,
  PopoverContent,
  PopoverTarget,
  Select,
  TagsInput,
} from "./index";
import { MyoxusUIProvider } from "./provider";

afterEach(() => cleanup());

describe("Facade PopoverContent", () => {
  test.each([undefined, false])(
    "forwards dropdown interaction boundaries with withinPortal=%s",
    (withinPortal) => {
      const onClick = vi.fn();
      const onKeyDown = vi.fn();
      const onPointerDown = vi.fn();

      const { container } = render(
        <MyoxusUIProvider>
          <Popover
            opened
            withArrow
            contentMeasure="reading"
            withinPortal={withinPortal}
          >
            <PopoverTarget>
              <button type="button" data-myoxus-ui-role="packet-bit-field">
                Trigger
              </button>
            </PopoverTarget>
            <PopoverContent
              onClick={onClick}
              onKeyDown={onKeyDown}
              onPointerDown={onPointerDown}
            >
              <button type="button">Inside</button>
            </PopoverContent>
          </Popover>
        </MyoxusUIProvider>,
      );

      expect(
        screen
          .getByRole("button", { name: "Trigger" })
          .getAttribute("data-myoxus-ui-role"),
      ).toBe("packet-bit-field");
      const content = screen
        .getByRole("button", { name: "Inside" })
        .closest('[data-myoxus-ui-role="popover-content"]');
      expect(container.contains(content)).toBe(withinPortal === false);

      fireEvent.click(content!);
      fireEvent.keyDown(content!, { key: "Escape" });
      fireEvent.pointerDown(content!);

      expect(onClick).toHaveBeenCalledOnce();
      expect(onKeyDown).toHaveBeenCalledOnce();
      expect(onPointerDown).toHaveBeenCalledOnce();
    },
  );

  test("forwards clickOutsideCapture so outside elements stopping bubble propagation still dismiss", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider env="test">
        <button type="button" onMouseDown={(event) => event.stopPropagation()}>
          Canvas blocker
        </button>
        <Popover
          opened
          clickOutsideCapture
          closeOnClickOutside
          onChange={onChange}
        >
          <PopoverTarget>
            <button type="button">Trigger</button>
          </PopoverTarget>
          <PopoverContent>
            <span>Popover body</span>
          </PopoverContent>
        </Popover>
      </MyoxusUIProvider>,
    );

    fireEvent.mouseDown(screen.getByRole("button", { name: "Canvas blocker" }));
    expect(onChange).toHaveBeenCalledWith(false);
  });

  test("keeps parent Popover open when choosing options from nested Select, TagsInput, ColorInput, and LocalizedDateInput", async () => {
    const user = userEvent.setup();
    const onPopoverChange = vi.fn();
    const onSelectChange = vi.fn();
    const onTagsChange = vi.fn();
    const onColorChange = vi.fn();
    const onDateChange = vi.fn();

    function NestedControlsPopover() {
      const [opened, setOpened] = useState(true);
      const [selectValue, setSelectValue] = useState("alpha");
      const [tagsValue, setTagsValue] = useState<string[]>([]);
      const [colorValue, setColorValue] = useState("#1e96eb");
      const [dateValue, setDateValue] = useState<string | null>("2026-06-20");

      return (
        <div>
          <button type="button">Outside target</button>
          <Popover
            opened={opened}
            hideDetached={false}
            onChange={(next) => {
              setOpened(next);
              onPopoverChange(next);
            }}
          >
            <PopoverTarget>
              <button type="button">Open inspector</button>
            </PopoverTarget>
            <PopoverContent>
              <Select
                label="Layout"
                data={[
                  { value: "alpha", label: "Alpha" },
                  { value: "beta", label: "Beta" },
                ]}
                value={selectValue}
                comboboxProps={{
                  hideDetached: false,
                  transitionProps: { duration: 0 },
                }}
                onChange={(next) => {
                  setSelectValue(next);
                  onSelectChange(next);
                }}
              />
              <TagsInput
                label="Tags"
                data={["backend", "frontend"]}
                value={tagsValue}
                comboboxProps={{
                  hideDetached: false,
                  transitionProps: { duration: 0 },
                }}
                onChange={(next) => {
                  setTagsValue(next);
                  onTagsChange(next);
                }}
              />
              <ColorInput
                label="Fill"
                value={colorValue}
                swatches={["#ff0000", "#00ff00"]}
                popoverProps={{
                  hideDetached: false,
                  transitionProps: { duration: 0 },
                }}
                onChange={(next) => {
                  setColorValue(next);
                  onColorChange(next);
                }}
              />
              <LocalizedDateInput
                label="Due date"
                locale="en"
                value={dateValue}
                popoverProps={{
                  hideDetached: false,
                  transitionProps: { duration: 0 },
                }}
                onChange={(next) => {
                  setDateValue(next);
                  onDateChange(next);
                }}
              />
            </PopoverContent>
          </Popover>
        </div>
      );
    }

    render(
      <MyoxusUIProvider>
        <NestedControlsPopover />
      </MyoxusUIProvider>,
    );

    const popoverDropdown = document.querySelector(
      '[data-myoxus-ui-role="popover-content"]',
    ) as HTMLElement | null;
    expect(popoverDropdown).not.toBeNull();

    // 1. Select option click stays inside Popover dropdown
    await user.click(screen.getByRole("combobox", { name: "Layout" }));
    const selectOption = await screen.findByRole("option", { name: "Beta" });
    expect(popoverDropdown!.contains(selectOption)).toBe(true);
    await user.click(selectOption);
    expect(onSelectChange).toHaveBeenLastCalledWith("beta");
    expect(onPopoverChange).not.toHaveBeenCalled();

    // 2. TagsInput suggestion click stays inside Popover dropdown
    await user.click(screen.getByRole("combobox", { name: "Tags" }));
    const tagOption = await screen.findByRole("option", { name: "frontend" });
    expect(popoverDropdown!.contains(tagOption)).toBe(true);
    await user.click(tagOption);
    expect(onTagsChange).toHaveBeenLastCalledWith(["frontend"]);
    expect(onPopoverChange).not.toHaveBeenCalled();

    // 3. ColorInput swatch click stays inside Popover dropdown
    await user.click(screen.getByLabelText("Fill"));
    const swatch = popoverDropdown!.querySelector(
      ".mantine-ColorInput-dropdown button.mantine-ColorSwatch-root",
    ) as HTMLButtonElement | null;
    expect(swatch).not.toBeNull();
    await user.click(swatch!);
    expect(onColorChange).toHaveBeenCalledWith("#ff0000");
    expect(onPopoverChange).not.toHaveBeenCalled();

    // 4. LocalizedDateInput calendar day click stays inside Popover dropdown
    await user.click(screen.getByLabelText("Due date"));
    const calendarDay = await screen.findByRole("button", {
      name: "21 June 2026",
    });
    expect(popoverDropdown!.contains(calendarDay)).toBe(true);
    await user.click(calendarDay);
    expect(onDateChange).toHaveBeenLastCalledWith("2026-06-21");
    expect(onPopoverChange).not.toHaveBeenCalled();

    // 5. Clicking truly outside still closes the parent Popover
    await user.click(screen.getByRole("button", { name: "Outside target" }));
    expect(onPopoverChange).toHaveBeenCalledWith(false);
  });

  test("preserves child-owned data-myoxus-ui-role when withRoles is false", () => {
    function RowTarget(props: Record<string, unknown>) {
      const { "data-myoxus-ui-role": role = "structure-tree-row", ...rest } =
        props;
      return (
        <div
          {...rest}
          data-myoxus-ui-role={String(role)}
          data-testid="custom-row-target"
        >
          Row
        </div>
      );
    }

    render(
      <MyoxusUIProvider>
        <Popover opened={false} withRoles={false}>
          <PopoverTarget>
            <RowTarget />
          </PopoverTarget>
          <PopoverContent>Body</PopoverContent>
        </Popover>
      </MyoxusUIProvider>,
    );

    expect(
      screen
        .getByTestId("custom-row-target")
        .getAttribute("data-myoxus-ui-role"),
    ).toBe("structure-tree-row");
  });
});
