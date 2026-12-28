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
import userEvent from "@testing-library/user-event";
import type { HTMLAttributes, ReactElement } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  ColorSwatch,
  ConfirmModal,
  ContextMenu,
  FileMenuItem,
  IconButton,
  Menu,
  MenuSearch,
  MenuItem,
  MenuOptionButton,
  MenuOptionGroup,
  MenuPanel,
  MenuScrollableSection,
  MenuSection,
  MenuSectionLabel,
  MenuSeparator,
  MenuSub,
  MenuSummaryRow,
  MenuTrigger,
  Modal,
  SelectionIndicator,
  SplitMenuButton,
  SwatchSelectTrigger,
  Tooltip,
} from "./index";
import { MyoxusUIProvider } from "./provider";

function renderWithProvider(ui: ReactElement) {
  return render(<MyoxusUIProvider env="test">{ui}</MyoxusUIProvider>);
}

describe("facade menu primitives", () => {
  afterEach(() => {
    cleanup();
  });

  test("native menu search receives opening focus instead of the menu placeholder", async () => {
    renderWithProvider(
      <Menu
        items={
          <>
            <MenuSearch aria-label="Find command" />
            <MenuItem>Insert</MenuItem>
          </>
        }
      >
        <MenuTrigger>Commands</MenuTrigger>
      </Menu>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Commands" }));
    const search = await screen.findByRole("searchbox", {
      name: "Find command",
    });
    await waitFor(() => expect(document.activeElement).toBe(search));
  });

  test("a dialog menu stays in its owning modal and can select without dismissing the dialog", async () => {
    const select = vi.fn();
    const close = vi.fn();
    renderWithProvider(
      <Modal open title="Recording settings" onOpenChange={close}>
        <Menu
          items={
            <>
              <MenuOptionButton>Keep title</MenuOptionButton>
              <MenuItem onSelect={select}>{"Today's journal"}</MenuItem>
            </>
          }
        >
          <MenuTrigger>Saving mode</MenuTrigger>
        </Menu>
      </Modal>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Saving mode" }));
    const item = await screen.findByRole("menuitem", {
      name: "Today's journal",
      hidden: true,
    });
    expect(screen.getByRole("dialog").contains(item)).toBe(true);
    fireEvent.keyDown(screen.getByRole("button", { name: "Keep title" }), {
      key: "Escape",
    });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(close).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Saving mode" }));
    const reopenedItem = await screen.findByRole("menuitem", {
      name: "Today's journal",
    });
    fireEvent.click(reopenedItem);
    expect(select).toHaveBeenCalledOnce();
    expect(close).not.toHaveBeenCalled();
  });

  test("renders dropdown menus through the Myoxus facade instead of old component barrels", async () => {
    const handleSelect = vi.fn();
    const contentRef = vi.fn();
    const onPointerDown = vi.fn();
    const onClick = vi.fn();

    renderWithProvider(
      <Menu
        title="Actions"
        contentRef={contentRef}
        contentOptions={{ onPointerDown, onClick }}
        items={
          <>
            <MenuItem
              lang="de"
              selected
              title="Primäre Aktion"
              onSelect={handleSelect}
            >
              Primary action
            </MenuItem>
            <MenuSeparator />
            <MenuSub items={<MenuItem>Nested action</MenuItem>}>
              More actions
            </MenuSub>
          </>
        }
      >
        <MenuTrigger>Open actions</MenuTrigger>
      </Menu>,
    );

    const trigger = screen.getByRole("button", { name: /open actions/i });
    fireEvent.click(trigger);

    const item = await screen.findByRole("menuitem", {
      name: /primary action/i,
      hidden: true,
    });
    const dropdown = screen.getByRole("menu", { hidden: true });
    expect(contentRef).toHaveBeenCalledWith(dropdown);
    fireEvent.pointerDown(dropdown);
    fireEvent.click(dropdown);
    expect(onPointerDown).toHaveBeenCalledOnce();
    expect(onClick).toHaveBeenCalledOnce();
    expect(item.dataset.myoxusUiRole).toBe("menu-item");
    expect(item.getAttribute("style")).toContain("--mantine-font-family-nav");
    expect(item.getAttribute("style")).not.toContain(
      "--myoxus-typography-nav-family",
    );
    expect(item.getAttribute("lang")).toBe("de");
    expect(item.getAttribute("title")).toBe("Primäre Aktion");
    expect(screen.getByText("Actions")).not.toBeNull();
    expect(screen.getByRole("separator", { hidden: true })).not.toBeNull();

    fireEvent.click(item);
    expect(handleSelect).toHaveBeenCalledTimes(1);
    await waitFor(() => {
      expect(trigger.getAttribute("aria-expanded")).toBe("false");
    });
  });

  test("keeps native keyboard focus inside ordinary dropdown menus", async () => {
    const handleMove = vi.fn();
    const user = userEvent.setup();

    renderWithProvider(
      <Menu
        items={
          <>
            <MenuItem>Open</MenuItem>
            <MenuItem>Open beside</MenuItem>
            <MenuItem>Open in new tab</MenuItem>
            <MenuItem>Favourite</MenuItem>
            <Tooltip
              content="Choose a destination folder"
              events={{ focus: true, hover: true, touch: false }}
            >
              <MenuItem onSelect={handleMove}>Move to folder</MenuItem>
            </Tooltip>
          </>
        }
      >
        <MenuTrigger>Database menu</MenuTrigger>
      </Menu>,
    );

    const trigger = screen.getByRole("button", { name: "Database menu" });
    trigger.focus();
    await user.keyboard("{Enter}");
    await screen.findByRole("menuitem", { name: "Move to folder" });

    await user.keyboard(
      "{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}",
    );
    expect(document.activeElement).toBe(
      screen.getByRole("menuitem", { name: "Move to folder" }),
    );
    expect((await screen.findByRole("tooltip")).textContent).toBe(
      "Choose a destination folder",
    );
    await user.keyboard("{Enter}");

    expect(handleMove).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(document.activeElement).toBe(trigger));
  });

  test("gives custom menu targets valid button semantics", () => {
    const CustomTrigger = (props: HTMLAttributes<HTMLDivElement>) => (
      <div {...props} data-testid="custom-menu-trigger" />
    );

    renderWithProvider(
      <Menu items={<MenuItem>Action</MenuItem>}>
        <CustomTrigger>Open custom menu</CustomTrigger>
      </Menu>,
    );

    const trigger = screen.getByTestId("custom-menu-trigger");
    expect(trigger.getAttribute("role")).toBe("button");
    expect(trigger.getAttribute("aria-haspopup")).toBe("menu");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
  });

  test("uses an icon menu target tooltip as its accessible name", () => {
    renderWithProvider(
      <Menu items={<MenuItem>Action</MenuItem>}>
        <IconButton tooltip="More actions" />
      </Menu>,
    );

    expect(screen.getByRole("button", { name: "More actions" })).not.toBeNull();
  });

  test("opens context menus on right-click and closes after item selection", () => {
    const handleSelect = vi.fn();

    renderWithProvider(
      <ContextMenu
        asChild
        items={<MenuItem onSelect={handleSelect}>Open document</MenuItem>}
      >
        <div>Document row</div>
      </ContextMenu>,
    );

    fireEvent.contextMenu(screen.getByText("Document row"), {
      clientX: 32,
      clientY: 48,
    });

    const item = screen.getByRole("menuitem", { name: /open document/i });
    expect(
      item.closest("[data-myoxus-ui-role='context-menu-content']"),
    ).not.toBeNull();
    expect(item.dataset.myoxusUiRole).toBe("menu-item");

    fireEvent.click(item);
    expect(handleSelect).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menuitem", { name: /open document/i })).toBe(
      null,
    );
  });

  test("assigns a semantic Myoxus button role to non-native menu triggers", async () => {
    renderWithProvider(
      <Menu items={<MenuItem>Use template</MenuItem>}>
        <span>
          Template
          <input aria-label="Nested control" />
        </span>
      </Menu>,
    );

    const trigger = screen.getByRole("button", { name: "Template" });
    expect(trigger.dataset.myoxusUiRole).toBe("button:inline-menu-trigger");

    fireEvent.keyDown(screen.getByRole("textbox", { name: "Nested control" }), {
      key: "Enter",
    });
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    fireEvent.keyDown(trigger, { key: "Enter" });
    expect(
      await screen.findByRole("menuitem", {
        hidden: true,
        name: /use template/i,
      }),
    ).not.toBeNull();
    fireEvent.keyDown(trigger, { key: " " });
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
  });

  test("opens menus from swatch select triggers", async () => {
    renderWithProvider(
      <Menu items={<MenuItem>Facade QA Tag</MenuItem>}>
        <SwatchSelectTrigger
          aria-label="Tags: Facade QA Tag"
          color="#2f80ed"
          label="Facade QA Tag"
        />
      </Menu>,
    );

    const trigger = screen.getByRole("button", {
      name: /tags: facade qa tag/i,
    });
    fireEvent.click(trigger);

    expect(
      await screen.findByRole("menuitem", {
        hidden: true,
        name: /facade qa tag/i,
      }),
    ).not.toBeNull();
  });

  test("uses Mantine unstyled buttons for primitive fallback triggers", async () => {
    renderWithProvider(
      <Menu items={<MenuItem>Use template</MenuItem>}>Template</Menu>,
    );

    const trigger = screen.getByRole("button", { name: "Template" });
    expect(trigger.className).toContain("mantine-UnstyledButton-root");
    expect(trigger.dataset.myoxusUiRole).toBe("button:inline-menu-trigger");

    fireEvent.click(trigger);
    expect(
      await screen.findByRole("menuitem", {
        hidden: true,
        name: /use template/i,
      }),
    ).not.toBeNull();
  });

  test("keeps menu styling in Mantine/facade contracts", () => {
    renderWithProvider(
      <ContextMenu
        asChild
        items={<MenuItem type="danger">Delete document</MenuItem>}
      >
        <div>Document row</div>
      </ContextMenu>,
    );

    fireEvent.contextMenu(screen.getByText("Document row"), {
      clientX: 32,
      clientY: 48,
    });

    const item = screen.getByRole("menuitem", { name: /delete document/i });
    const style = item.getAttribute("style") ?? "";
    expect(style).toContain("--mantine-font-family-nav");
    expect(style).toContain("--myoxus-error-color");
    expect(style).not.toContain("--myoxus-typography-nav-family");
  });

  test("renders display-menu structure through facade roles instead of product CSS classes", () => {
    renderWithProvider(
      <MenuPanel panelWidth="display" data-testid="display-menu-panel">
        <MenuSection>
          <MenuSectionLabel>Display properties</MenuSectionLabel>
          <MenuOptionGroup>
            <MenuOptionButton active>Tags</MenuOptionButton>
            <MenuOptionButton>Updated</MenuOptionButton>
          </MenuOptionGroup>
        </MenuSection>
        <MenuSummaryRow label="Grouping" value="Created" />
      </MenuPanel>,
    );

    const panel = screen.getByTestId("display-menu-panel");
    expect(panel.dataset.myoxusUiRole).toBe("menu-panel");
    expect(panel.getAttribute("style")).toContain(
      "min(22rem, calc(100vw - 2rem))",
    );
    expect(screen.getByText("Display properties").dataset.myoxusUiRole).toBe(
      "menu-section-label",
    );
    expect(
      screen.getByText("Grouping").parentElement?.dataset.myoxusUiRole,
    ).toBe("menu-summary-row");

    const activeOption = screen.getByRole("button", { name: "Tags" });
    const inactiveOption = screen.getByRole("button", { name: "Updated" });
    expect(activeOption.getAttribute("aria-pressed")).toBe("true");
    expect(activeOption.style.background).toContain("--myoxus-hover-color");
    expect(activeOption.getAttribute("style")).not.toContain(
      "--myoxus-typography-nav-family",
    );
    expect(inactiveOption.dataset.active).toBe("false");
    expect(inactiveOption.style.background).toBe("transparent");
    expect(inactiveOption.style.borderColor).toContain("--myoxus-border-color");
  });

  test("distinguishes active keyboard focus from checked menu selection", () => {
    renderWithProvider(
      <MenuPanel data-testid="member-selector-panel">
        <MenuItem active data-testid="active-member">
          Alice
        </MenuItem>
        <MenuItem checked data-testid="checked-member">
          Bob
        </MenuItem>
      </MenuPanel>,
    );

    const active = screen.getByTestId("active-member");
    const checked = screen.getByTestId("checked-member");
    expect(active.dataset.active).toBe("true");
    expect(active.dataset.checked).toBeUndefined();
    expect(active.getAttribute("style")).toContain("--myoxus-hover-color");
    expect(checked.dataset.checked).toBe("true");
    expect(checked.dataset.active).toBeUndefined();
  });

  test("owns large submenu panels without product width CSS", () => {
    renderWithProvider(
      <MenuPanel
        panelPadding="comfortable"
        panelWidth="large"
        data-testid="large-menu-panel"
      >
        Share
      </MenuPanel>,
    );

    const panel = screen.getByTestId("large-menu-panel");
    expect(panel.dataset.myoxusUiRole).toBe("menu-panel");
    expect(panel.getAttribute("style")).toContain("max-width: calc(100vw");
  });

  test("projects shared panel widths onto dropdown and submenu content", async () => {
    renderWithProvider(
      <Menu
        contentOptions={{
          panelPadding: "comfortable",
          panelWidth: "large",
          "data-testid": "large-menu-dropdown",
        }}
        items={
          <MenuSub
            subContentOptions={{
              panelPadding: "comfortable",
              panelWidth: "large",
              "data-testid": "large-submenu-dropdown",
            }}
            items={<MenuItem>Nested action</MenuItem>}
          >
            Share submenu
          </MenuSub>
        }
      >
        <MenuTrigger>Open share actions</MenuTrigger>
      </Menu>,
    );

    fireEvent.click(
      screen.getByRole("button", { name: /open share actions/i }),
    );

    const dropdown = await screen.findByTestId("large-menu-dropdown");
    expect(dropdown.getAttribute("style")).toContain("max-width: calc(100vw");

    fireEvent.mouseEnter(
      screen.getByRole("menuitem", { name: /share submenu/i }),
    );

    const submenu = await screen.findByTestId("large-submenu-dropdown");
    expect(submenu.getAttribute("style")).toContain("max-width: calc(100vw");
  });

  test("lets a rich submenu owner close its controlled panel after commit", async () => {
    const view = renderWithProvider(
      <Menu
        rootOptions={{ open: true }}
        items={
          <MenuSub
            items={<input aria-label="Link value" />}
            subOptions={{ open: true }}
          >
            Link
          </MenuSub>
        }
      >
        <MenuTrigger>More actions</MenuTrigger>
      </Menu>,
    );

    expect(
      await screen.findByRole("textbox", { name: "Link value" }),
    ).not.toBeNull();

    view.rerender(
      <MyoxusUIProvider>
        <Menu
          rootOptions={{ open: true }}
          items={
            <MenuSub
              items={<input aria-label="Link value" />}
              subOptions={{ open: false }}
            >
              Link
            </MenuSub>
          }
        >
          <MenuTrigger>More actions</MenuTrigger>
        </Menu>
      </MyoxusUIProvider>,
    );

    await waitFor(() => {
      expect(screen.queryByRole("textbox", { name: "Link value" })).toBeNull();
    });
  });

  test("runs a submenu parent command once and honors its close-on-click contract", async () => {
    const activate = vi.fn();
    renderWithProvider(
      <Menu
        items={
          <MenuSub
            triggerOptions={{ onClick: activate, closeMenuOnClick: true }}
            items={<MenuItem>Frame preset</MenuItem>}
          >
            Frame
          </MenuSub>
        }
      >
        <MenuTrigger>More tools</MenuTrigger>
      </Menu>,
    );

    fireEvent.click(screen.getByRole("button", { name: "More tools" }));
    const frame = await screen.findByRole("menuitem", { name: "Frame" });
    fireEvent.mouseDown(frame);
    fireEvent.click(frame);

    expect(activate).toHaveBeenCalledTimes(1);
    await waitFor(() => {
      expect(screen.queryByRole("menuitem", { name: "Frame" })).toBeNull();
    });
  });

  test("keeps non-closing submenu choices open for consecutive selection", async () => {
    const handleSelect = vi.fn();
    renderWithProvider(
      <Menu
        items={
          <MenuSub
            items={
              <>
                <MenuItem
                  closeMenuOnClick={false}
                  onSelect={() => handleSelect("outline")}
                >
                  Outline
                </MenuItem>
                <MenuItem
                  closeMenuOnClick={false}
                  onSelect={() => handleSelect("comments")}
                >
                  Comments
                </MenuItem>
              </>
            }
          >
            Tools
          </MenuSub>
        }
      >
        <MenuTrigger>Open tools</MenuTrigger>
      </Menu>,
    );

    const rootTrigger = screen.getByRole("button", { name: "Open tools" });
    fireEvent.click(rootTrigger);
    fireEvent.mouseEnter(
      await screen.findByRole("menuitem", { name: "Tools" }),
    );
    const outlineItem = await screen.findByRole("menuitem", {
      name: "Outline",
    });
    const rootDropdown = outlineItem.closest<HTMLElement>(
      '[data-myoxus-ui-role="menu-content"]',
    );
    expect(rootDropdown).not.toBeNull();
    expect(rootDropdown?.style.maxHeight).toBe("");
    expect(rootDropdown?.style.overflowY).toBe("");

    // A real pointer click dispatches mousedown before click. The nested
    // Mantine menu remains inside the root dropdown, so no outside interaction
    // closes the root before closeMenuOnClick can preserve it.
    fireEvent.mouseDown(outlineItem);
    fireEvent.click(outlineItem);
    outlineItem.focus();
    fireEvent.keyDown(outlineItem, { key: "ArrowDown" });

    const commentsItem = await screen.findByRole("menuitem", {
      name: "Comments",
    });
    expect(document.activeElement).toBe(commentsItem);
    fireEvent.mouseDown(commentsItem);
    fireEvent.click(commentsItem);

    expect(handleSelect.mock.calls).toEqual([["outline"], ["comments"]]);
    expect(rootTrigger.getAttribute("aria-expanded")).toBe("true");
    expect(screen.queryByRole("menuitem", { name: "Outline" })).not.toBeNull();
  });

  test("floats nested MenuSub dropdowns with fixed positioning inside ContextMenu", async () => {
    renderWithProvider(
      <ContextMenu
        items={<MenuSub items={<MenuItem>Add tag</MenuItem>}>Tags</MenuSub>}
      >
        <div>Right-click target</div>
      </ContextMenu>,
    );

    fireEvent.contextMenu(screen.getByText("Right-click target"), {
      clientX: 120,
      clientY: 160,
    });
    fireEvent.mouseEnter(await screen.findByRole("menuitem", { name: "Tags" }));
    const nestedItem = await screen.findByRole("menuitem", { name: "Add tag" });
    const subDropdown = nestedItem.closest<HTMLElement>(
      '[data-myoxus-ui-role="menu-sub-content"]',
    );
    expect(subDropdown).not.toBeNull();
    expect(subDropdown?.getAttribute("data-fixed")).toBe("true");
  });

  test("places and directs submenu disclosure on the preferred opening side with per-level gutter", async () => {
    renderWithProvider(
      <Menu
        items={
          <>
            <MenuItem prefixIcon={<span data-testid="sibling-icon" />}>
              Rename
            </MenuItem>
            <MenuSub
              subContentOptions={{ side: "left" }}
              triggerOptions={{
                prefixIcon: <span data-testid="sub-icon" />,
              }}
              items={
                <MenuItem prefixIcon={<span data-testid="child-icon" />}>
                  Calendar
                </MenuItem>
              }
            >
              Tools
            </MenuSub>
          </>
        }
      >
        <MenuTrigger>Open tools</MenuTrigger>
      </Menu>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open tools" }));
    const submenuTrigger = await screen.findByRole("menuitem", {
      name: "Tools",
    });
    const disclosure = submenuTrigger.querySelector<SVGElement>(
      '[data-myoxus-ui-role="menu-sub-disclosure-icon"]',
    );

    expect(disclosure?.dataset.menuSubSide).toBe("left");
    expect(disclosure?.getAttribute("style")).toContain("rotate(180deg)");
    expect(disclosure?.closest('[data-position="left"]')).not.toBeNull();
    expect(
      submenuTrigger.querySelector(
        '[data-position="right"] [data-myoxus-ui-role="menu-sub-disclosure-icon"]',
      ),
    ).toBeNull();
    expect(
      submenuTrigger.querySelector(
        '[data-myoxus-ui-role="menu-sub-right-spacer"]',
      ),
    ).not.toBeNull();

    // Sibling MenuItem at the same dropdown level reserves the leading gutter.
    const siblingItem = await screen.findByRole("menuitem", { name: "Rename" });
    expect(
      siblingItem.querySelector(
        '[data-position="left"] [data-myoxus-ui-role="menu-left-disclosure-gutter"]',
      ),
    ).not.toBeNull();

    // Opening the child submenu resets the per-level store so child items are
    // not spuriously indented when the child dropdown has no left submenus.
    fireEvent.mouseEnter(submenuTrigger);
    const childItem = await screen.findByRole("menuitem", { name: "Calendar" });
    expect(
      childItem.querySelector(
        '[data-myoxus-ui-role="menu-left-disclosure-gutter"]',
      ),
    ).toBeNull();
  });

  test("derives every closed submenu disclosure from the parent menu alignment", async () => {
    renderWithProvider(
      <Menu
        contentOptions={{ side: "bottom", align: "end" }}
        items={
          <>
            <MenuSub items={<MenuItem>Outline</MenuItem>}>Tools</MenuSub>
            <MenuSub items={<MenuItem>Markdown</MenuItem>}>Import</MenuSub>
            <MenuSub items={<MenuItem>PDF</MenuItem>}>Export</MenuSub>
            <MenuSub
              subContentOptions={{ side: "right" }}
              items={<MenuItem>Explicit action</MenuItem>}
            >
              Explicit right
            </MenuSub>
          </>
        }
      >
        <MenuTrigger>Open document menu</MenuTrigger>
      </Menu>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open document menu" }));

    for (const name of ["Tools", "Import", "Export"]) {
      const trigger = await screen.findByRole("menuitem", { name });
      const disclosure = trigger.querySelector<SVGElement>(
        '[data-myoxus-ui-role="menu-sub-disclosure-icon"]',
      );
      expect(disclosure?.dataset.menuSubSide).toBe("left");
      expect(disclosure?.closest('[data-position="left"]')).not.toBeNull();
      expect(
        trigger.querySelector(
          '[data-position="right"] [data-myoxus-ui-role="menu-sub-disclosure-icon"]',
        ),
      ).toBeNull();
    }

    const explicitTrigger = await screen.findByRole("menuitem", {
      name: "Explicit right",
    });
    const explicitDisclosure = explicitTrigger.querySelector<SVGElement>(
      '[data-myoxus-ui-role="menu-sub-disclosure-icon"]',
    );
    expect(explicitDisclosure?.dataset.menuSubSide).toBe("right");
    expect(
      explicitDisclosure?.closest('[data-position="right"]'),
    ).not.toBeNull();
    expect(
      explicitTrigger.querySelector(
        '[data-position="left"] [data-myoxus-ui-role="menu-left-disclosure-gutter"]',
      ),
    ).not.toBeNull();
  });

  test("uses Mantine FileButton for file-backed menu actions without visible native input chrome", async () => {
    const handleFile = vi.fn();

    renderWithProvider(
      <Menu
        items={
          <FileMenuItem
            accept=".ics,text/calendar"
            inputUiRole="journal-footer-file-input"
            onFile={handleFile}
          >
            Import calendar
          </FileMenuItem>
        }
      >
        <MenuTrigger>Open actions</MenuTrigger>
      </Menu>,
    );

    fireEvent.click(screen.getByRole("button", { name: /open actions/i }));

    const menuItem = await screen.findByRole("menuitem", {
      hidden: true,
      name: /import calendar/i,
    });
    expect(menuItem.dataset.myoxusUiRole).toBe("menu-item");

    const input = document.querySelector<HTMLInputElement>(
      'input[type="file"][data-myoxus-ui-role="journal-footer-file-input"]',
    );
    expect(input).not.toBeNull();
    expect(input?.getAttribute("aria-hidden")).toBe("true");
    expect(input?.tabIndex).toBe(-1);

    const file = new File(["BEGIN:VCALENDAR\nEND:VCALENDAR"], "calendar.ics", {
      type: "text/calendar",
    });
    Object.defineProperty(input, "files", {
      configurable: true,
      value: [file],
    });
    fireEvent.change(input!);

    expect(handleFile).toHaveBeenCalledWith(file);
  });

  test("renders split menu buttons through facade-owned layout", async () => {
    const onClick = vi.fn();

    renderWithProvider(
      <SplitMenuButton
        label="Copy Link"
        menuRootOptions={{ defaultOpen: false }}
        menuItems={<MenuItem>Copy page link</MenuItem>}
        actionTestId="copy-link-action"
        menuTestId="copy-link-menu-trigger"
        onClick={onClick}
        shortcut="Ctrl + Shift + C"
      />,
    );

    const label = screen.getByText("Copy Link");
    const root = label.closest("[data-myoxus-ui-role='split-menu-button']");
    expect(root).not.toBeNull();
    expect(root?.getAttribute("style")).toContain("width: 100%");
    const action = screen.getByTestId("copy-link-action");
    expect(action.dataset.myoxusUiRole).toBe("split-menu-button-action");
    expect(action.style.getPropertyValue("--button-hover-color")).toContain(
      "--myoxus-btn-primary-hover-fg",
    );
    expect(action.style.background).toBe("");
    expect(action.style.color).toBe("");

    fireEvent.click(action);
    expect(onClick).toHaveBeenCalledTimes(1);

    const trigger = screen.getByTestId("copy-link-menu-trigger");
    expect(trigger.dataset.myoxusUiRole).toBe("split-menu-button-trigger");
    expect(trigger.getAttribute("aria-label")).toMatch(
      /^(Open menu|com\.myoxus\.common\.open-menu)$/,
    );
    expect(trigger.getAttribute("style")).toContain("--button-bg");
    expect(trigger.style.background).toBe("");
    expect(trigger.style.color).toBe("");

    fireEvent.click(trigger);
    expect(
      await screen.findByRole("menuitem", { name: /copy page link/i }),
    ).not.toBeNull();
  });

  test("allows split menu buttons to opt out of fluid toolbar width", () => {
    renderWithProvider(
      <SplitMenuButton
        fluid={false}
        label="New doc"
        menuItems={<MenuItem>New page</MenuItem>}
        menuTestId="new-page-menu-trigger"
        onClick={vi.fn()}
        variant="secondary"
      />,
    );

    const root = screen
      .getByText("New doc")
      .closest("[data-myoxus-ui-role='split-menu-button']") as HTMLElement;

    expect(root.style.width).toBe("max-content");
    expect(root.style.flexGrow).toBe("0");
    expect(root.style.flexShrink).toBe("0");
    expect(root.style.flexBasis).toBe("auto");
  });

  test("renders sidebar Variant A split button with elevated neutral surface, container-anchored menu, and 1.75rem trigger", async () => {
    const onAction = vi.fn();
    renderWithProvider(
      <SplitMenuButton
        actionTestId="sidebar-new-page-button"
        label="Neues Dokument"
        menuAriaLabel="Menü öffnen"
        menuItems={<MenuItem>Seite</MenuItem>}
        menuTestId="sidebar-new-page-menu-trigger"
        onClick={onAction}
        variant="sidebar"
      />,
    );

    const action = screen.getByTestId("sidebar-new-page-button");
    const trigger = screen.getByTestId("sidebar-new-page-menu-trigger");
    const root = action.closest("[data-myoxus-ui-role='split-menu-button']");
    expect(action.style.getPropertyValue("--button-bg")).toContain(
      "--myoxus-background-primary-color",
    );
    expect(action.style.getPropertyValue("--button-hover")).toContain(
      "--myoxus-hover-color",
    );
    expect(action.style.getPropertyValue("--button-bd")).toContain(
      "--myoxus-border-color",
    );
    expect(action.style.height).toBe("2rem");
    expect(trigger.style.width).toBe("1.75rem");
    expect(trigger.style.height).toBe("2rem");
    expect(trigger.getAttribute("aria-label")).toBe("Menü öffnen");
    expect(trigger.getAttribute("aria-haspopup")).toBe("menu");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(root?.getAttribute("aria-haspopup")).toBeNull();

    // Clicking the primary action must not toggle the container-anchored menu.
    fireEvent.click(action);
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("menuitem", { name: "Seite" })).toBeNull();

    // Clicking the chevron opens the dropdown with aria-expanded on the trigger.
    fireEvent.click(trigger);
    expect(
      await screen.findByRole("menuitem", { name: "Seite" }),
    ).not.toBeNull();
    expect(trigger.getAttribute("aria-expanded")).toBe("true");

    // Clicking the primary action while open closes the dropdown cleanly.
    fireEvent.click(action);
    expect(onAction).toHaveBeenCalledTimes(2);
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
  });

  test("split menu button delegates lifecycle callbacks and keyboard dismissal through MenuInternal", async () => {
    const onOpen = vi.fn();
    const onClose = vi.fn();
    renderWithProvider(
      <SplitMenuButton
        actionTestId="lifecycle-action"
        label="Action"
        menuItems={<MenuItem>Option A</MenuItem>}
        menuRootOptions={{ onOpen, onClose }}
        menuTestId="lifecycle-trigger"
        onClick={vi.fn()}
      />,
    );

    const trigger = screen.getByTestId("lifecycle-trigger");
    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    expect(
      await screen.findByRole("menuitem", { name: "Option A" }),
    ).not.toBeNull();
    expect(onOpen).toHaveBeenCalledTimes(1);

    fireEvent.keyDown(trigger, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(trigger.getAttribute("aria-expanded")).toBe("false");

    // Respects closeOnEscape: false on trigger keydown.
    cleanup();
    const onBlockedClose = vi.fn();
    renderWithProvider(
      <SplitMenuButton
        label="Locked"
        menuItems={<MenuItem>Stay Open</MenuItem>}
        menuRootOptions={{
          defaultOpen: true,
          closeOnEscape: false,
          onClose: onBlockedClose,
        }}
        menuTestId="locked-trigger"
        onClick={vi.fn()}
      />,
    );
    const lockedTrigger = screen.getByTestId("locked-trigger");
    fireEvent.keyDown(lockedTrigger, { key: "Escape" });
    expect(onBlockedClose).not.toHaveBeenCalled();
    expect(lockedTrigger.getAttribute("aria-expanded")).toBe("true");
  });

  test("confirm modal closes after a successful async confirm action", async () => {
    const handleConfirm = vi.fn().mockResolvedValue(undefined);
    const handleOpenChange = vi.fn();

    renderWithProvider(
      <ConfirmModal
        open
        title="Delete document?"
        confirmText="Delete"
        onConfirm={handleConfirm}
        onOpenChange={handleOpenChange}
      />,
    );

    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));

    await waitFor(() => {
      expect(handleConfirm).toHaveBeenCalledTimes(1);
      expect(handleOpenChange).toHaveBeenCalledWith(false);
    });
  });

  test("owns bounded option lists and selection indicators without product menu CSS", async () => {
    renderWithProvider(
      <Menu
        items={
          <MenuScrollableSection data-testid="color-section">
            <MenuItem
              checked
              prefixIcon={
                <ColorSwatch
                  color="var(--myoxus-tag-blue)"
                  shape="circle"
                  size="var(--mantine-spacing-lg)"
                />
              }
            >
              Blue
            </MenuItem>
          </MenuScrollableSection>
        }
      >
        <MenuTrigger>Colors</MenuTrigger>
      </Menu>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Colors" }));

    const section = await screen.findByTestId("color-section");
    expect(section.dataset.myoxusUiRole).toBe("menu-scrollable-section");
    expect(section.getAttribute("style")).toContain(
      "calc(\n    calc(var(--mantine-spacing-2xl) + var(--mantine-spacing-sm)) * 5\n  )",
    );
    const content = section.querySelector(
      '[data-myoxus-ui-role="menu-scrollable-section-content"]',
    ) as HTMLElement;
    expect(content.style.width).toBe("100%");
    expect(
      screen.getByRole("menuitem", { hidden: true, name: "Blue" }).dataset
        .checked,
    ).toBe("true");

    cleanup();
    renderWithProvider(
      <>
        <SelectionIndicator selected data-testid="selected" />
        <SelectionIndicator selected={false} data-testid="not-selected" />
      </>,
    );

    expect(screen.getByTestId("selected").dataset.myoxusUiRole).toBe(
      "selection-indicator",
    );
    expect(screen.getByTestId("selected").dataset.selected).toBe("true");
    expect(screen.getByTestId("selected").getAttribute("style")).toContain(
      "--myoxus-primary-color",
    );
    expect(screen.getByTestId("not-selected").dataset.selected).toBe("false");
    expect(screen.getByTestId("not-selected").getAttribute("style")).toContain(
      "opacity: 0",
    );
  });

  test("forwards clickOutsideCapture to dismiss even when outside handlers stop bubbling", async () => {
    const onClose = vi.fn();
    renderWithProvider(
      <div>
        <button
          type="button"
          data-testid="outside-stopper"
          onMouseDown={(event) => event.stopPropagation()}
        >
          Outside
        </button>
        <Menu
          rootOptions={{
            defaultOpen: true,
            clickOutsideCapture: true,
            onClose,
          }}
          items={<MenuItem>Action</MenuItem>}
        >
          <MenuTrigger>Open</MenuTrigger>
        </Menu>
      </div>,
    );

    expect(
      await screen.findByRole("menuitem", { name: "Action" }),
    ).toBeDefined();
    fireEvent.mouseDown(screen.getByTestId("outside-stopper"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
