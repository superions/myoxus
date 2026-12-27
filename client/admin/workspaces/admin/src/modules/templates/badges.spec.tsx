/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, test } from "vitest";

import {
  diagramComplexityLabel,
  diagramFormatLabel,
  diagramTypeLabel,
  TemplateInstanceStateBadge,
  TemplateKindBadge,
  templateInstanceStateKind,
  templateJobKind,
  templateJobStateKind,
  templateProvisioningModeKind,
  templateRevisionStateKind,
  templateSelectionModeKind,
  templateSourceKind,
  templateStatusKind,
} from "./badges";

describe("template badges", () => {
  afterEach(() => {
    cleanup();
  });

  test("normalizes current GraphQL PascalCase enum values", () => {
    expect(templateStatusKind("Active")).toBe("active");
    expect(templateStatusKind("Disabled")).toBe("disabled");
    expect(templateStatusKind("Archived")).toBe("archived");
    expect(templateSourceKind("Builtin")).toBe("builtin");
    expect(templateSourceKind("Bundle")).toBe("bundle");
    expect(templateRevisionStateKind("Published")).toBe("published");
    expect(templateRevisionStateKind("Validated")).toBe("validated");
    expect(templateSelectionModeKind("PinnedRevision")).toBe("pinnedRevision");
    expect(templateSelectionModeKind("Published")).toBe("published");
    expect(templateProvisioningModeKind("SeedOnce")).toBe("seedOnce");
    expect(templateProvisioningModeKind("ManagedUntilLocalEdit")).toBe(
      "managedUntilLocalEdit",
    );
    expect(templateProvisioningModeKind("ManualUpdate")).toBe("manualUpdate");
    expect(templateInstanceStateKind("Ok")).toBe("ok");
    expect(templateInstanceStateKind("UpdateAvailable")).toBe(
      "updateAvailable",
    );
    expect(templateInstanceStateKind("Detached")).toBe("detached");
    expect(templateInstanceStateKind("Retired")).toBe("retired");
    expect(templateInstanceStateKind("Error")).toBe("error");
    expect(templateJobKind("Import")).toBe("import");
    expect(templateJobKind("Reconcile")).toBe("reconcile");
    expect(templateJobStateKind("Completed")).toBe("completed");
    expect(templateJobStateKind("Running")).toBe("running");
    expect(templateJobStateKind("Pending")).toBe("pending");
    expect(templateJobStateKind("Failed")).toBe("failed");
    expect(templateJobStateKind("Cancelled")).toBe("cancelled");
  });

  test("renders distinct semantic badges for presentation and diagram template kinds", () => {
    const { rerender, container } = render(
      <MyoxusUIProvider env="test">
        <TemplateKindBadge kind="diagram" />
      </MyoxusUIProvider>,
    );
    const diagramBadge = screen
      .getByText("Diagram")
      .closest("[data-myoxus-ui-role]");
    expect(diagramBadge?.getAttribute("data-myoxus-ui-role")).toBe(
      "badge:tag.teal",
    );

    rerender(
      <MyoxusUIProvider env="test">
        <TemplateKindBadge kind="presentation" />
      </MyoxusUIProvider>,
    );
    const presBadge = screen
      .getByText("Presentation")
      .closest("[data-myoxus-ui-role]");
    expect(presBadge?.getAttribute("data-myoxus-ui-role")).toBe("badge:info");

    rerender(
      <MyoxusUIProvider env="test">
        <TemplateKindBadge kind="document" />
      </MyoxusUIProvider>,
    );
    expect(
      container.querySelector('[data-myoxus-ui-role^="badge:"]'),
    ).toBeNull();
    expect(screen.queryByText("Diagram")).toBeNull();
    expect(screen.queryByText("Presentation")).toBeNull();
  });

  test("formats diagram format, complexity, and localized diagram family labels", () => {
    const fakeI18n = {
      t: (key: string) =>
        ({
          "admin.templates.diagram.complexity.starter": "Starter",
          "admin.templates.diagram.complexity.advanced": "Advanced",
          "com.myoxus.editor.mermaid.diagram-type-flowchart": "Flussdiagramm",
          "com.myoxus.editor.mermaid.diagram-type-sequence": "Sequenzdiagramm",
          "com.myoxus.editor.mermaid.diagram-type-state": "Zustandsdiagramm",
        })[key] ?? key,
    };
    expect(diagramFormatLabel("mermaid")).toBe("Mermaid");
    expect(diagramFormatLabel("bpmn")).toBe("BPMN");
    expect(diagramComplexityLabel(fakeI18n, "starter")).toBe("Starter");
    expect(diagramComplexityLabel(fakeI18n, "advanced")).toBe("Advanced");
    expect(diagramTypeLabel(fakeI18n, "flowchart")).toBe("Flussdiagramm");
    expect(diagramTypeLabel(fakeI18n, "sequenceDiagram")).toBe(
      "Sequenzdiagramm",
    );
    expect(diagramTypeLabel(fakeI18n, "stateDiagram-v2")).toBe(
      "Zustandsdiagramm",
    );
    expect(diagramTypeLabel(fakeI18n, "bpmn")).toBe("BPMN");
    // Missing translation key falls back to the English family label map.
    expect(diagramTypeLabel(fakeI18n, "erDiagram")).toBe("ER Diagram");
    expect(diagramTypeLabel(fakeI18n, "customFamily")).toBe("customFamily");
    expect(diagramTypeLabel(fakeI18n, "")).toBe("\u2014");
  });

  test("renders Customized locally badge with hover- and focus-accessible tooltip for Detached instance state", async () => {
    const tooltipCopy =
      "This workspace edited the template locally. Central template updates will not overwrite it.";
    const { unmount } = render(
      <MyoxusUIProvider env="test">
        <TemplateInstanceStateBadge state="Detached" />
      </MyoxusUIProvider>,
    );

    const badge = screen
      .getByText("Customized locally")
      .closest<HTMLElement>("[data-myoxus-ui-role]");
    expect(badge).not.toBeNull();
    expect(badge?.tabIndex).toBe(0);
    expect(screen.queryByText("Detached")).toBeNull();

    fireEvent.mouseEnter(badge!);
    await waitFor(() => {
      expect(screen.getByText(tooltipCopy)).not.toBeNull();
    });

    unmount();

    const user = userEvent.setup();
    render(
      <MyoxusUIProvider env="test">
        <TemplateInstanceStateBadge state="Detached" />
      </MyoxusUIProvider>,
    );
    await user.tab();
    await waitFor(() => {
      expect(screen.getByText(tooltipCopy)).not.toBeNull();
    });
  });
});
