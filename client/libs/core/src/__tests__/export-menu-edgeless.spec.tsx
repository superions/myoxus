/** @vitest-environment happy-dom */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import type { ReactNode } from "react";

vi.mock("@myoxus/ui-facade", () => ({
  MenuItem: ({
    children,
    disabled,
    onSelect,
    suffix,
    "data-testid": testId,
    "aria-disabled": ariaDisabled,
    "aria-description": description,
  }: {
    children: ReactNode;
    disabled?: boolean;
    onSelect?: () => void;
    suffix?: ReactNode;
    "data-testid"?: string;
    "aria-disabled"?: boolean;
    "aria-description"?: string;
  }) => (
    <button
      data-testid={testId}
      aria-disabled={ariaDisabled}
      aria-description={description}
      disabled={disabled}
      onClick={onSelect}
    >
      {children}
      {suffix}
    </button>
  ),
  MenuSectionLabel: ({
    children,
    "data-testid": testId,
  }: {
    children: ReactNode;
    "data-testid"?: string;
  }) => <div data-testid={testId}>{children}</div>,
  MenuSeparator: () => <hr />,
  MenuSub: ({ items }: { items: ReactNode }) => <div>{items}</div>,
  Tooltip: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("@myoxus/track", () => ({
  track: { $: { header: { docOptions: { export: () => {} } } } },
}));
vi.mock("@myoxus/icons/react", () => ({
  ExportIcon: () => null,
  ExportToHtmlIcon: () => null,
  ExportToMarkdownIcon: () => null,
  ExportToPngIcon: () => null,
  FileTextIcon: () => null,
  PageIcon: () => null,
  PrinterIcon: () => null,
  FileIconDocxIcon: () => null,
  FileIconPptxIcon: () => null,
  InformationIcon: () => null,
  WorkflowIcon: () => null,
}));
import { ExportMenuItems } from "../components/page-list/export-menu";

afterEach(cleanup);
describe("document export menu", () => {
  test.each(["page", "edgeless"] as const)(
    "groups export formats cleanly in %s, gates Word/ODT to Page, and gates PowerPoint to Edgeless with frames",
    (mode) => {
      const exportHandler = vi.fn();
      render(
        <ExportMenuItems
          exportHandler={exportHandler}
          hasFrames
          pageMode={mode}
        />,
      );
      expect(screen.getByTestId("export-section-documents")).toBeTruthy();
      expect(screen.getByTestId("export-section-web-text")).toBeTruthy();
      expect(screen.getByTestId("export-section-archive")).toBeTruthy();
      expect(screen.queryByTestId("export-section-diagrams")).toBeNull();

      const pdf = screen.getByTestId(
        "export-to-pdf-export",
      ) as HTMLButtonElement;
      expect(pdf.disabled).toBe(false);
      expect(
        screen.queryByTestId("export-to-pdf-export-unavailable-tag"),
      ).toBeNull();
      const word = screen.getByTestId("export-to-docx");
      const odt = screen.getByTestId("export-to-odt");
      const pptx = screen.getByTestId("export-to-pptx");
      expect(word.getAttribute("aria-disabled")).toBe(
        mode === "edgeless" ? "true" : null,
      );
      expect(odt.getAttribute("aria-disabled")).toBe(
        mode === "edgeless" ? "true" : null,
      );
      expect(pptx.getAttribute("aria-disabled")).toBe(
        mode === "page" ? "true" : null,
      );
      expect(pdf.nextElementSibling).toBe(word);
      expect(word.nextElementSibling).toBe(odt);
      expect(odt.nextElementSibling).toBe(pptx);
      if (mode === "edgeless") {
        expect(screen.queryByTestId("export-to-png")).toBeNull();
      } else {
        expect(screen.getByTestId("export-to-png")).toBeTruthy();
      }
      fireEvent.click(word);
      fireEvent.click(odt);
      fireEvent.click(pptx);
      expect(exportHandler.mock.calls).toEqual(
        mode === "page" ? [["docx"], ["odt"]] : [["pptx"]],
      );
    },
  );

  test("applies shared officeUnavailableReason consistently to both Word and OpenDocument", () => {
    const exportHandler = vi.fn();
    render(
      <ExportMenuItems
        exportHandler={exportHandler}
        officeUnavailableReason="Offline workspace"
        pageMode="page"
      />,
    );
    const word = screen.getByTestId("export-to-docx");
    const odt = screen.getByTestId("export-to-odt");
    expect(word.getAttribute("aria-disabled")).toBe("true");
    expect(odt.getAttribute("aria-disabled")).toBe("true");
    expect(word.getAttribute("aria-description")).toBe("Offline workspace");
    expect(odt.getAttribute("aria-description")).toBe("Offline workspace");
    fireEvent.click(word);
    fireEvent.click(odt);
    expect(exportHandler).not.toHaveBeenCalled();
  });

  test("disables PowerPoint export in Edgeless mode when the document has zero frames", () => {
    const exportHandler = vi.fn();
    render(
      <ExportMenuItems
        exportHandler={exportHandler}
        hasFrames={false}
        pageMode="edgeless"
      />,
    );
    const pptx = screen.getByTestId("export-to-pptx");
    expect(pptx.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(pptx);
    expect(exportHandler).not.toHaveBeenCalled();
  });
});
