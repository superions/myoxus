// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  ColorInput,
  FormSelect,
  Input,
  Menu,
  MenuItem,
  Modal,
  MultiSelect,
  MyoxusSelect,
  MyoxusTextarea,
  PasswordInput,
  SearchInput,
  TagsInput,
  ToolbarRibbon,
  ToolbarRibbonGroup,
  ToolbarRibbonRow,
  ToolbarRibbonSelect,
  ToolbarRibbonTab,
  ToolbarRibbonTabPanel,
  ToolbarRibbonTabs,
  ToolbarRibbonTabsList,
} from "./index";
import { MyoxusUIProvider } from "./provider";

afterEach(() => {
  cleanup();
});

test("read-only native tags retain values without removal controls", () => {
  const onChange = vi.fn();
  const { rerender } = render(
    <MyoxusUIProvider>
      <TagsInput
        label="Hosts"
        value={["one.example"]}
        readOnly
        onChange={onChange}
      />
    </MyoxusUIProvider>,
  );
  const input = screen.getByRole("combobox", {
    name: "Hosts",
  }) as HTMLInputElement;
  expect(input.readOnly).toBe(true);
  expect(
    input.closest('[data-myoxus-ui-role="form-tags-input-root"]'),
  ).not.toBeNull();
  expect(screen.getByText("one.example").textContent).toBe("one.example");
  expect(screen.queryByRole("button")).toBeNull();
  expect(onChange).not.toHaveBeenCalled();

  rerender(
    <MyoxusUIProvider>
      <TagsInput
        label="Hosts"
        value={["one.example"]}
        removeLabel={(value) => `Remove ${value}`}
        onChange={onChange}
      />
    </MyoxusUIProvider>,
  );
  const removeButton = screen.getByRole("button", {
    name: "Remove one.example",
  });
  expect(removeButton.getAttribute("data-myoxus-ui-role")).toBe(
    "removable-badge-remove",
  );
});

function ControlledOptionalColor({
  onChange,
  fixOnBlur,
}: {
  readonly onChange: (value: string) => void;
  readonly fixOnBlur?: boolean;
}) {
  const [value, setValue] = useState("#112233");
  return (
    <>
      <ColorInput
        allowEmpty
        fixOnBlur={fixOnBlur}
        label="Optional color"
        onChange={(nextValue) => {
          setValue(nextValue);
          onChange(nextValue);
        }}
        value={value}
      />
      <output aria-label="Current optional color">{value || "empty"}</output>
    </>
  );
}

describe("Facade Input", () => {
  test("owns technical monospace input styling through Mantine theme variables", () => {
    render(
      <MyoxusUIProvider>
        <Input label="Slug" mono />
      </MyoxusUIProvider>,
    );

    const input = screen.getByLabelText("Slug");
    const root = input.closest("[data-myoxus-ui-role='settings-input']");
    expect(root).not.toBeNull();
    expect(input.getAttribute("style") ?? "").toContain(
      "--mantine-font-family-monospace",
    );
  });

  test("owns borderless row input chrome without product CSS classes", () => {
    render(
      <MyoxusUIProvider>
        <Input label="Search members" noBorder />
      </MyoxusUIProvider>,
    );

    const input = screen.getByLabelText("Search members");
    const style = input.getAttribute("style") ?? "";
    expect(style).toContain("background: transparent");
    expect(style).toContain("border-color: transparent");
    expect(style).toContain("box-shadow: none");
  });

  test("exposes full-width input layout as a facade option", () => {
    render(
      <MyoxusUIProvider>
        <Input label="Search documents" block />
      </MyoxusUIProvider>,
    );

    const root = screen
      .getByLabelText("Search documents")
      .closest("[data-myoxus-ui-role='settings-input']");
    expect(root?.getAttribute("style")).toContain("width: 100%");
  });

  test("preserves native inline validation messages", () => {
    render(
      <MyoxusUIProvider>
        <Input label="Database name" error="Enter a database name" />
      </MyoxusUIProvider>,
    );

    expect(screen.getByText("Enter a database name").textContent).toBe(
      "Enter a database name",
    );
    expect(
      screen.getByLabelText("Database name").getAttribute("aria-invalid"),
    ).toBe("true");
  });

  test("preserves a controlled empty color through change and blur", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <ControlledOptionalColor onChange={onChange} />
      </MyoxusUIProvider>,
    );

    const input = screen.getByLabelText("Optional color") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "" } });

    expect(onChange).toHaveBeenCalledWith("");
    expect(input.value).toBe("");
    expect(screen.getByLabelText("Current optional color").textContent).toBe(
      "empty",
    );

    fireEvent.blur(input);

    expect(input.value).toBe("");
    expect(screen.getByLabelText("Current optional color").textContent).toBe(
      "empty",
    );
  });

  test("preserves Source CSS colors and closes the child picker before an enclosing form", () => {
    const parentKeyDown = vi.fn();
    render(
      <MyoxusUIProvider>
        <div onKeyDown={parentKeyDown}>
          <ControlledOptionalColor onChange={() => {}} fixOnBlur={false} />
        </div>
      </MyoxusUIProvider>,
    );
    const input = screen.getByLabelText("Optional color") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "transparent" } });
    fireEvent.blur(input);
    expect(input.value).toBe("transparent");
    fireEvent.focus(input);
    fireEvent.keyDown(input, { key: "Escape" });
    expect(parentKeyDown).not.toHaveBeenCalled();
    expect(input.value).toBe("transparent");
    fireEvent.keyDown(input, { key: "Escape" });
    expect(parentKeyDown).toHaveBeenCalledOnce();
  });

  test("localizes password visibility and updates the accessible action", () => {
    render(
      <MyoxusUIProvider>
        <PasswordInput label="Password" value="secret" />
      </MyoxusUIProvider>,
    );

    const password = screen.getByLabelText("Password");
    expect(password.getAttribute("type")).toBe("password");

    fireEvent.mouseDown(screen.getByRole("button", { name: "Show" }));

    expect(screen.getByLabelText("Password").getAttribute("type")).toBe("text");
    expect(screen.getByRole("button", { name: "Hide" })).not.toBeNull();
  });

  test("routes ColorInput through MantineColorInput unconditionally without native type=color fallback", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <ColorInput label="Accent color" value="#1e96eb" onChange={onChange} />
      </MyoxusUIProvider>,
    );

    const input = screen.getByLabelText("Accent color") as HTMLInputElement;
    expect(input.getAttribute("type")).not.toBe("color");
    expect(input.value).toBe("#1e96eb");
    fireEvent.change(input, { target: { value: "#334455" } });
    expect(onChange).toHaveBeenCalledWith("#334455");
  });

  test("assigns a discernible accessible name to the ColorInput eye-dropper button when supported", () => {
    const previousEyeDropper = (window as { EyeDropper?: unknown }).EyeDropper;
    (window as { EyeDropper?: unknown }).EyeDropper = class MockEyeDropper {
      open = async () => ({ sRGBHex: "#123456" });
    };
    try {
      const { rerender } = render(
        <MyoxusUIProvider>
          <ColorInput label="Primary" value="#1e96eb" onChange={() => {}} />
        </MyoxusUIProvider>,
      );

      expect(screen.getByRole("button", { name: "Pick color" })).not.toBeNull();

      rerender(
        <MyoxusUIProvider>
          <ColorInput
            label="Primary"
            value="#1e96eb"
            eyeDropperButtonProps={{ "aria-label": "Sample color" }}
            onChange={() => {}}
          />
        </MyoxusUIProvider>,
      );

      expect(
        screen.getByRole("button", { name: "Sample color" }),
      ).not.toBeNull();
    } finally {
      if (previousEyeDropper === undefined) {
        delete (window as { EyeDropper?: unknown }).EyeDropper;
      } else {
        (window as { EyeDropper?: unknown }).EyeDropper = previousEyeDropper;
      }
    }
  });

  test("portals ColorInput popover into the owning Modal layer when rendered inside a modal", () => {
    render(
      <MyoxusUIProvider>
        <Modal open title="Tag settings" onOpenChange={() => {}}>
          <ColorInput
            label="Tag color"
            value="#6366f1"
            onChange={() => {}}
            popoverProps={{
              hideDetached: false,
              transitionProps: { duration: 0 },
            }}
          />
        </Modal>
      </MyoxusUIProvider>,
    );

    const input = screen.getByLabelText("Tag color");
    fireEvent.focus(input);

    const modalPortal = document.querySelector("[data-myoxus-modal-portal]");
    const dropdown = modalPortal?.querySelector(".mantine-ColorInput-dropdown");
    expect(dropdown).not.toBeNull();
    expect(dropdown?.getAttribute("style") ?? "").toContain(
      "var(--mb-z-index)",
    );
  });

  test("handles PasswordInput noBorder styling without DOM attribute leaks and preserves error text", () => {
    render(
      <MyoxusUIProvider>
        <PasswordInput
          label="API token"
          noBorder
          error="Token is required"
          value=""
          onChange={() => {}}
        />
      </MyoxusUIProvider>,
    );

    const input = screen.getByLabelText("API token");
    const root = input.closest("[data-myoxus-ui-role='auth-password-input']");
    const inputWrapper = input.closest(".mantine-PasswordInput-input");
    expect(input.hasAttribute("noborder")).toBe(false);
    expect(root?.hasAttribute("noborder")).toBe(false);
    const style = inputWrapper?.getAttribute("style") ?? "";
    expect(style).toContain("background: transparent");
    expect(style).toContain("border-color: transparent");
    expect(style).toContain("box-shadow: none");
    const errorNode = screen.getByText("Token is required");
    expect(errorNode.textContent).toBe("Token is required");
    expect(errorNode.getAttribute("style") ?? "").toContain(
      "var(--myoxus-error-color)",
    );
    expect(input.getAttribute("aria-invalid")).toBe("true");
  });

  test("renders PasswordInput and TextInput validation errors with semantic error border and text color", () => {
    render(
      <MyoxusUIProvider>
        <PasswordInput
          label="Git token"
          error="Required"
          value=""
          onChange={() => {}}
        />
      </MyoxusUIProvider>,
    );

    const input = screen.getByLabelText("Git token");
    const inputWrapper = input.closest(".mantine-PasswordInput-input");
    const errorNode = screen.getByText("Required");
    expect(inputWrapper?.getAttribute("style") ?? "").toContain(
      "var(--myoxus-error-color)",
    );
    expect(errorNode.getAttribute("style") ?? "").toContain(
      "var(--myoxus-error-color)",
    );
  });

  test("exposes full-width select layout as a facade option", () => {
    render(
      <MyoxusUIProvider>
        <MyoxusSelect
          label="Workspace"
          data={[{ value: "alpha", label: "Alpha" }]}
          onChange={() => {}}
          block
        />
      </MyoxusUIProvider>,
    );

    const root = screen
      .getByRole("combobox", { name: "Workspace" })
      .closest("[data-myoxus-ui-role='settings-select-root']");
    expect(root?.getAttribute("style")).toContain("max-width: 100%");
  });

  test("exposes an intrinsic select layout for compact controls", () => {
    render(
      <MyoxusUIProvider>
        <MyoxusSelect
          aria-label="Zoom"
          contentSized
          data={[{ value: "100", label: "100%" }]}
          onChange={() => {}}
          value="100"
        />
      </MyoxusUIProvider>,
    );

    const input = screen.getByRole("combobox", { name: "Zoom" });
    const root = input.closest(
      "[data-myoxus-ui-role='settings-select-root']",
    ) as HTMLElement | null;
    expect(root?.style.width).toBe("fit-content");
    expect(root?.style.maxWidth).toBe("100%");
    expect(input.style.fieldSizing).toBe("content");
  });

  test("opens a select and submits the chosen option", async () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <MyoxusSelect
          label="Workspace"
          data={[
            { value: "alpha", label: "Alpha" },
            { value: "beta", label: "Beta" },
          ]}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("combobox", { name: "Workspace" }));
    fireEvent.click(await screen.findByRole("option", { name: "Beta" }));

    expect(onChange).toHaveBeenCalledOnce();
    expect(onChange).toHaveBeenCalledWith("beta");
  });

  test("exposes a native form select without settings width chrome", () => {
    render(
      <MyoxusUIProvider>
        <FormSelect
          label="Workspace target"
          data={[{ value: "remote", label: "Remote" }]}
          onChange={() => {}}
        />
      </MyoxusUIProvider>,
    );

    const root = screen
      .getByRole("combobox", { name: "Workspace target" })
      .closest("[data-myoxus-ui-role='form-select']");
    expect(root?.getAttribute("style") ?? "").not.toContain("max-width");
  });

  test("exposes one semantic root for multi-select values and actions", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <MultiSelect
          aria-label="Available locales"
          data={[{ value: "en", label: "English" }]}
          value={["en"]}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    expect(
      screen
        .getByRole("combobox", { name: "Available locales" })
        .closest('[data-myoxus-ui-role="form-multi-select-root"]'),
    ).not.toBeNull();
    const remove = screen.getByRole("button", { name: "Delete" });
    expect(remove.tabIndex).toBe(0);
    fireEvent.click(remove);
    expect(onChange).toHaveBeenCalledWith([]);
  });

  test("routes clearable select resets through the facade clear contract", () => {
    const onChange = vi.fn();
    const onClear = vi.fn();
    const { container } = render(
      <MyoxusUIProvider>
        <MyoxusSelect
          label="Workspace"
          data={[{ value: "alpha", label: "Alpha" }]}
          value="alpha"
          clearable
          onChange={onChange}
          onClear={onClear}
        />
      </MyoxusUIProvider>,
    );

    const clearButton = container.querySelector(
      "button[aria-hidden='true']",
    ) as HTMLButtonElement | null;
    expect(clearButton).not.toBeNull();
    fireEvent.click(clearButton!);

    expect(onClear).toHaveBeenCalledOnce();
    expect(onChange).not.toHaveBeenCalled();
  });

  test("SearchInput renders role=searchbox with clickable clear button and hides clear when disabled or readOnly", () => {
    const onChange = vi.fn();
    const onClear = vi.fn();
    const { rerender } = render(
      <MyoxusUIProvider>
        <SearchInput
          aria-label="Filter documents"
          value="roadmap"
          onChange={onChange}
          onClear={onClear}
        />
      </MyoxusUIProvider>,
    );

    const searchbox = screen.getByRole("searchbox", {
      name: "Filter documents",
    }) as HTMLInputElement;
    expect(searchbox.dataset.myoxusUiRole).toBe("search-input");
    const wrapper = searchbox.parentElement as HTMLElement | null;
    expect(wrapper?.getAttribute("style")).toContain(
      "--input-right-section-pointer-events: auto",
    );

    const clearBtn = screen.getByRole("button", {
      name: /Clear search|com\.myoxus\.database\.view\.clear-search/,
    });
    fireEvent.click(clearBtn);
    expect(onChange).toHaveBeenCalledWith("");
    expect(onClear).toHaveBeenCalledOnce();

    rerender(
      <MyoxusUIProvider>
        <SearchInput
          aria-label="Filter documents"
          value="roadmap"
          disabled
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );
    expect(
      screen.queryByRole("button", {
        name: /Clear search|com\.myoxus\.database\.view\.clear-search/,
      }),
    ).toBeNull();

    rerender(
      <MyoxusUIProvider>
        <SearchInput
          aria-label="Filter documents"
          value="roadmap"
          readOnly
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );
    expect(
      screen.queryByRole("button", {
        name: /Clear search|com\.myoxus\.database\.view\.clear-search/,
      }),
    ).toBeNull();
  });

  test("SearchInput clears uncontrolled defaultValue state and emits empty value", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <SearchInput
          aria-label="Quick filter"
          clearLabel="Reset filter"
          defaultValue="alpha"
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    const searchbox = screen.getByRole("searchbox", {
      name: "Quick filter",
    }) as HTMLInputElement;
    expect(searchbox.value).toBe("alpha");

    fireEvent.click(screen.getByRole("button", { name: "Reset filter" }));
    expect(searchbox.value).toBe("");
    expect(onChange).toHaveBeenCalledWith("");
    expect(screen.queryByRole("button", { name: "Reset filter" })).toBeNull();
  });

  test("SearchInput honors leftSection={null} and composes clear button with custom rightSection", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <SearchInput
          aria-label="Custom sections"
          leftSection={null}
          rightSection={<span data-testid="search-hotkey">⌘K</span>}
          value="docs"
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    const searchbox = screen.getByRole("searchbox", {
      name: "Custom sections",
    });
    expect(
      searchbox.parentElement?.querySelector(
        ".mantine-Input-section[data-position='left']",
      ),
    ).toBeNull();
    expect(screen.getByTestId("search-hotkey")).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByRole("button", {
        name: /Clear search|com\.myoxus\.database\.view\.clear-search/,
      }),
    ).toBeInstanceOf(HTMLButtonElement);
  });

  test("MyoxusTextarea presentation='cell' strips form chrome and inherits host cell typography", () => {
    render(
      <MyoxusUIProvider>
        <MyoxusTextarea
          aria-label="Inline cell editor"
          presentation="cell"
          value="Revenue"
          onChange={() => {}}
        />
      </MyoxusUIProvider>,
    );

    const textarea = screen.getByLabelText(
      "Inline cell editor",
    ) as HTMLTextAreaElement;
    expect(textarea.getAttribute("data-presentation")).toBe("cell");
    expect(textarea.getAttribute("data-myoxus-ui-role")).toBe(
      "form-textarea:cell",
    );
    const style = textarea.getAttribute("style") ?? "";
    expect(style).toContain("background: transparent");
    expect(style).toContain("color: inherit");
    expect(style).toContain("font-family: inherit");
    expect(style).toContain("box-shadow: none");
    expect(style).toContain("resize: none");
  });

  test("ToolbarRibbonGroup and ToolbarRibbonSelect compose cleanly with Menu targets", async () => {
    const onSelect = vi.fn();
    render(
      <MyoxusUIProvider>
        <ToolbarRibbon>
          <ToolbarRibbonGroup label="Font">
            <Menu
              items={<MenuItem onSelect={onSelect}>IBM Plex Sans</MenuItem>}
            >
              <ToolbarRibbonSelect
                data-testid="ribbon-font-trigger"
                width="9.75rem"
                tooltip="Font"
              >
                Default font
              </ToolbarRibbonSelect>
            </Menu>
          </ToolbarRibbonGroup>
        </ToolbarRibbon>
      </MyoxusUIProvider>,
    );

    expect(screen.getByText("Font").getAttribute("data-myoxus-ui-role")).toBe(
      "toolbar-ribbon-group-label",
    );
    const trigger = screen.getByTestId("ribbon-font-trigger");
    expect(trigger.getAttribute("data-myoxus-ui-role")).toBe(
      "toolbar-ribbon-select",
    );
    expect(trigger.style.width).toBe("9.75rem");

    fireEvent.click(trigger);
    fireEvent.click(await screen.findByText("IBM Plex Sans"));
    expect(onSelect).toHaveBeenCalledOnce();
  });

  test("ToolbarRibbonTabs exposes WAI-ARIA tabs, roving tabIndex, keyboard navigation, contextual accent, and ribbon composition", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <ToolbarRibbon>
          <ToolbarRibbonTabs defaultValue="home" onChange={onChange}>
            <ToolbarRibbonTabsList
              aria-label="Ribbon tabs"
              endSlot={
                <button type="button" data-testid="ribbon-end-action">
                  Pin
                </button>
              }
            >
              <ToolbarRibbonTab value="home">Home</ToolbarRibbonTab>
              <ToolbarRibbonTab value="insert">Insert</ToolbarRibbonTab>
              <ToolbarRibbonTab value="disabled" disabled>
                Locked
              </ToolbarRibbonTab>
              <ToolbarRibbonTab value="table" variant="contextual">
                Table
              </ToolbarRibbonTab>
            </ToolbarRibbonTabsList>

            <ToolbarRibbonTabPanel value="home">
              <ToolbarRibbonRow>
                <ToolbarRibbonGroup label="Font">
                  <ToolbarRibbonSelect width="8rem">Body</ToolbarRibbonSelect>
                </ToolbarRibbonGroup>
              </ToolbarRibbonRow>
            </ToolbarRibbonTabPanel>
            <ToolbarRibbonTabPanel value="insert">
              <ToolbarRibbonRow>
                <ToolbarRibbonGroup label="Objects">
                  <ToolbarRibbonSelect width="8rem">Table</ToolbarRibbonSelect>
                </ToolbarRibbonGroup>
              </ToolbarRibbonRow>
            </ToolbarRibbonTabPanel>
            <ToolbarRibbonTabPanel value="disabled">
              <span>Locked commands</span>
            </ToolbarRibbonTabPanel>
            <ToolbarRibbonTabPanel value="table">
              <ToolbarRibbonRow>
                <ToolbarRibbonGroup label="Table">
                  <ToolbarRibbonSelect width="8rem">Style</ToolbarRibbonSelect>
                </ToolbarRibbonGroup>
              </ToolbarRibbonRow>
            </ToolbarRibbonTabPanel>
          </ToolbarRibbonTabs>
        </ToolbarRibbon>
      </MyoxusUIProvider>,
    );

    const tablist = screen.getByRole("tablist", { name: "Ribbon tabs" });
    expect(tablist.getAttribute("aria-orientation")).toBe("horizontal");
    expect(
      Array.from(tablist.children).every(
        (child) => child.getAttribute("role") === "tab",
      ),
    ).toBe(true);
    expect(tablist.contains(screen.getByTestId("ribbon-end-action"))).toBe(
      false,
    );

    const homeTab = screen.getByRole("tab", { name: "Home" });
    const insertTab = screen.getByRole("tab", { name: "Insert" });
    const disabledTab = screen.getByRole("tab", { name: "Locked" });
    const tableTab = screen.getByRole("tab", { name: "Table" });

    expect(homeTab.getAttribute("aria-selected")).toBe("true");
    expect(homeTab.tabIndex).toBe(0);
    expect(insertTab.getAttribute("aria-selected")).toBe("false");
    expect(insertTab.tabIndex).toBe(-1);
    expect(tableTab.getAttribute("data-myoxus-ui-variant")).toBe("contextual");
    expect(homeTab.getAttribute("data-myoxus-ui-variant")).toBeNull();

    const homePanel = screen.getByRole("tabpanel", { name: "Home" });
    expect(homeTab.getAttribute("aria-controls")).toBe(homePanel.id);
    expect(homePanel.getAttribute("aria-labelledby")).toBe(homeTab.id);
    expect(screen.getByText("Font")).not.toBeNull();

    homeTab.focus();
    fireEvent.keyDown(homeTab, { key: "ArrowRight" });
    expect(document.activeElement).toBe(insertTab);
    expect(insertTab.getAttribute("aria-selected")).toBe("true");
    expect(insertTab.tabIndex).toBe(0);
    expect(homeTab.tabIndex).toBe(-1);
    expect(onChange).toHaveBeenLastCalledWith("insert");

    // ArrowRight skips disabled tab and moves directly to contextual Table tab.
    fireEvent.keyDown(insertTab, { key: "ArrowRight" });
    expect(document.activeElement).toBe(tableTab);
    expect(disabledTab.getAttribute("aria-selected")).toBe("false");
    expect(tableTab.getAttribute("aria-selected")).toBe("true");
    expect(onChange).toHaveBeenLastCalledWith("table");

    fireEvent.keyDown(tableTab, { key: "Home" });
    expect(document.activeElement).toBe(homeTab);
    expect(homeTab.getAttribute("aria-selected")).toBe("true");

    fireEvent.keyDown(homeTab, { key: "End" });
    expect(document.activeElement).toBe(tableTab);
    expect(tableTab.getAttribute("aria-selected")).toBe("true");

    fireEvent.keyDown(tableTab, { key: "ArrowLeft" });
    expect(document.activeElement).toBe(insertTab);
    expect(insertTab.getAttribute("aria-selected")).toBe("true");
  });
});
