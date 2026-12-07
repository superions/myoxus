// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import type {
  EditorOutlineControls,
  EditorOutlineState,
} from "@virgultum/editor/shared/services";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { EditorDocumentOutline } from "./document-outline";

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {},
      {
        get: (_target, key) => () => String(key),
      },
    ),
}));

afterEach(cleanup);

function makeControls(
  entries: EditorOutlineState["entries"],
): EditorOutlineControls {
  const state: EditorOutlineState = {
    activeId: entries[0]?.id ?? null,
    edgeless: false,
    entries,
    hideHeader: true,
    labels: {
      title: "Outline",
      emptyPlaceholder: "No headings",
      previewSettings: "Preview settings",
      visibilityAndSort: "Sort",
      hiddenContents: "Hidden",
      hiddenNoticeTitle: "Hidden notice",
      hiddenNoticeBody: "Hidden body",
      hiddenNoticeActionPrefix: "",
      hiddenNoticeActionSuffix: "",
      modeBoth: "Both",
      modeEdgeless: "Edgeless",
      modePage: "Page",
      next: "Next",
      previous: "Previous",
    },
    notes: [],
    notice: false,
    readonly: false,
    showIcons: false,
    sorting: false,
    title: undefined,
  };
  return {
    subscribe: () => () => {},
    getSnapshot: () => state,
    bindScroll: () => () => {},
    bindNote: () => () => {},
    navigate: vi.fn(),
    select: vi.fn(),
    fit: vi.fn(),
    changeMode: vi.fn(),
    toggleIcons: vi.fn(),
    toggleSorting: vi.fn(),
    dismissNotice: vi.fn(),
    history: vi.fn(),
    window: vi.fn(),
  };
}

describe("EditorDocumentOutline", () => {
  test("renders full heading list with collapsible subtrees and instant filter", () => {
    const controls = makeControls([
      { id: "h1", label: "Overview", level: 0, icon: "Heading1Icon" },
      { id: "h2a", label: "Architecture", level: 1, icon: "Heading2Icon" },
      { id: "h3a", label: "Storage Layer", level: 2, icon: "Heading3Icon" },
      { id: "h1b", label: "Operations", level: 0, icon: "Heading1Icon" },
      { id: "h2b", label: "Deployment", level: 1, icon: "Heading2Icon" },
      { id: "h2c", label: "Monitoring", level: 1, icon: "Heading2Icon" },
    ]);

    const rendered = render(
      <MyoxusUIProvider env="test">
        <EditorDocumentOutline controls={controls} />
      </MyoxusUIProvider>,
    );

    // All 6 headings are visible without truncation.
    expect(rendered.getByText("Overview")).toBeDefined();
    expect(rendered.getByText("Storage Layer")).toBeDefined();
    expect(rendered.getByText("Monitoring")).toBeDefined();

    // Collapsing "Overview" hides its nested children while keeping sibling H1 "Operations".
    fireEvent.click(rendered.getByTestId("outline-collapse-h1"));
    expect(rendered.queryByText("Architecture")).toBeNull();
    expect(rendered.queryByText("Storage Layer")).toBeNull();
    expect(rendered.getByText("Operations")).toBeDefined();

    // Filtering bypasses collapsed state and shows matching deep headings.
    const filterInput = rendered.getByTestId("outline-filter-input");
    fireEvent.change(filterInput, { target: { value: "Storage" } });
    expect(rendered.getByText("Storage Layer")).toBeDefined();
    expect(rendered.queryByText("Operations")).toBeNull();

    // Clearing filter restores tree and collapse-all folds every parent heading.
    fireEvent.change(filterInput, { target: { value: "" } });
    fireEvent.click(rendered.getByTestId("outline-collapse-toggle"));
    expect(rendered.queryByText("Deployment")).toBeNull();
    expect(rendered.queryByText("Monitoring")).toBeNull();
    expect(rendered.getByText("Overview")).toBeDefined();
    expect(rendered.getByText("Operations")).toBeDefined();

    // Toggling again expands every branch.
    fireEvent.click(rendered.getByTestId("outline-collapse-toggle"));
    expect(rendered.getByText("Deployment")).toBeDefined();
    expect(rendered.getByText("Storage Layer")).toBeDefined();
  });
});
