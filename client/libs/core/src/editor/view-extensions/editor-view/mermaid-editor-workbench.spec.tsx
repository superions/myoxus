// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// @vitest-environment happy-dom

import {
  TemplateDocService,
  type WorkspaceDiagramTemplateBundleDescriptor,
} from "@myoxus/core/modules/template-doc";
import { getOrCreateI18n, I18nextProvider } from "@myoxus/i18n";
import { Framework, FrameworkRoot } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  createMermaidPageViewportState,
  createMermaidSourceEditIntent,
  getMermaidInitialSource,
  type MermaidBlockShellReactHostProps,
} from "@virgultum/block-mermaid";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { ReadingSnapshotContext } from "../../virgultum/doc-editor/reading-snapshot-context";
import {
  MermaidBlockShell,
  MermaidEmbeddedTitle,
} from "./mermaid-editor-workbench";

vi.unmock("@myoxus/i18n");

const GANTT_BUNDLE: WorkspaceDiagramTemplateBundleDescriptor = {
  templateId: "bundle-mermaid",
  slug: "myoxus-mermaid-templates",
  revisionId: "rev-1",
  version: "1.0.0",
  title: "Myoxus Mermaid Templates",
  description: null,
  format: "mermaid",
  coverUrl: null,
  updatedAt: null,
  templates: [
    {
      id: "gantt-release",
      diagramType: "gantt",
      category: "planning",
      complexity: "starter",
      title: "Product release roadmap",
      description: "Discovery and delivery milestones",
      tags: ["roadmap"],
      sourceUrl: "/api/templates/revisions/rev-1/diagrams/gantt-release/source",
      previewUrl: null,
      bundleTemplateId: "bundle-mermaid",
      bundleSlug: "myoxus-mermaid-templates",
      bundleRevisionId: "rev-1",
      bundleVersion: "1.0.0",
      bundleTitle: "Myoxus Mermaid Templates",
      format: "mermaid",
    },
  ],
};

function makeShellProps(
  overrides: Partial<MermaidBlockShellReactHostProps> = {},
): MermaidBlockShellReactHostProps {
  return {
    actions: null,
    body: <div data-testid="mermaid-body" />,
    canRedo: false,
    canUndo: false,
    diagramType: "gantt",
    focused: false,
    labels: {
      ariaBlock: "Mermaid diagram",
      controls: "Diagram controls",
      editor: "Mermaid source",
      emptyBlank: "Blank diagram",
      emptyImport: "Import file",
      emptyPaste: "Paste source",
      previewEmpty: "No diagram yet",
      pageZoom: "Zoom",
      pageZoomAuto: "Auto",
      pageZoomHelp: "Zoom level",
      pageZoomPercent: (percent) => `${percent}%`,
      pageCenter: "Center",
      pageSelectionBox: "Box select",
      pageSelectionPointer: "Pointer",
      pageSelectionTools: "Selection tools",
      source: "Source",
      sourcePlaceholder: "Enter Mermaid source",
      sourcePreview: "Preview",
      titlePlaceholder: "Untitled diagram",
      view: "View",
      visual: "Visual",
    },
    mode: "visual",
    pageViewport: createMermaidPageViewportState(),
    pageSelection: null,
    pageZoom: "auto",
    pageZoomDisabled: false,
    pageCenterDisabled: true,
    onBlockKeydown: vi.fn(),
    onActionTargetChange: vi.fn(),
    onHeaderActionTargetChange: vi.fn(),
    onModeChange: vi.fn(),
    onPageCenter: vi.fn(),
    onPageZoomChange: vi.fn(),
    onRedo: vi.fn(),
    onSelect: vi.fn(),
    onSelectionActionInvokerChange: vi.fn(),
    onSourceEdit: vi.fn(),
    onTitleChange: vi.fn(),
    onUndo: vi.fn(),
    readonly: false,
    showView: true,
    showPageActions: false,
    showPageViewportControls: false,
    source: getMermaidInitialSource("gantt"),
    sourceFirst: false,
    sourceState: "valid",
    staleProjection: false,
    sourcePreview: null,
    title: "Release plan",
    typeLabel: "Gantt",
    usesGfxOnlyDiagram: false,
    ...overrides,
  };
}

function renderWithTemplateService(
  ui: ReactNode,
  options?: {
    bundles?: readonly WorkspaceDiagramTemplateBundleDescriptor[];
    sourceText?: string;
    readingSnapshot?: boolean;
  },
) {
  const listDiagramTemplates = vi.fn(
    async () => options?.bundles ?? [GANTT_BUNDLE],
  );
  const loadDiagramTemplateSource = vi.fn(
    async () =>
      options?.sourceText ??
      "gantt\n  title Release\n  dateFormat YYYY-MM-DD\n  section Build\n  Ship :2026-05-01, 2d",
  );
  const framework = new Framework();
  framework.service(TemplateDocService, {
    listDiagramTemplates,
    loadDiagramTemplateSource,
  } as unknown as TemplateDocService);

  const tree = (
    <FrameworkRoot framework={framework.provider()}>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <MyoxusUIProvider env="test">
          {options?.readingSnapshot ? (
            <ReadingSnapshotContext.Provider value={true}>
              {ui}
            </ReadingSnapshotContext.Provider>
          ) : (
            ui
          )}
        </MyoxusUIProvider>
      </I18nextProvider>
    </FrameworkRoot>
  );

  return {
    listDiagramTemplates,
    loadDiagramTemplateSource,
    ...render(tree),
  };
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("MermaidBlockShell managed template picker", () => {
  test("degrades cleanly without crashing when rendered outside FrameworkRoot", () => {
    render(
      <I18nextProvider i18n={getOrCreateI18n()}>
        <MyoxusUIProvider env="test">
          <MermaidBlockShell props={makeShellProps()} />
        </MyoxusUIProvider>
      </I18nextProvider>,
    );

    expect(screen.getByTestId("mermaid-body")).toBeInstanceOf(HTMLElement);
    expect(screen.queryByTestId("mermaid-shell-templates")).toBeNull();
  });

  test("applies managed template directly from header on canonical blank source and confirms on non-blank source", async () => {
    const onSourceEdit = vi.fn();
    const view = renderWithTemplateService(
      <MermaidBlockShell props={makeShellProps({ onSourceEdit })} />,
    );

    fireEvent.click(await screen.findByTestId("mermaid-shell-templates"));
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-gantt-release"),
    );

    await waitFor(() => {
      expect(onSourceEdit).toHaveBeenCalledWith(
        createMermaidSourceEditIntent(
          "gantt\n  title Release\n  dateFormat YYYY-MM-DD\n  section Build\n  Ship :2026-05-01, 2d",
          { preserveMode: true },
        ),
      );
    });

    view.unmount();
    onSourceEdit.mockClear();

    renderWithTemplateService(
      <MermaidBlockShell
        props={makeShellProps({
          source:
            "gantt\n  title Existing\n  dateFormat YYYY-MM-DD\n  section Now\n  Task :2026-04-01, 1d",
          onSourceEdit,
        })}
      />,
    );

    fireEvent.click(await screen.findByTestId("mermaid-shell-templates"));
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-gantt-release"),
    );
    expect(onSourceEdit).not.toHaveBeenCalled();

    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() => {
      expect(onSourceEdit).toHaveBeenCalledTimes(1);
    });
  });

  test("mounts Browse templates trigger in emptyVisual state and hides pickers when readonly, readingSnapshot, or unknown", async () => {
    const onSourceEdit = vi.fn();
    const view = renderWithTemplateService(
      <MermaidBlockShell
        props={makeShellProps({
          source: "",
          emptyVisual: {
            onBlankDiagram: vi.fn(),
            onFileImport: vi.fn(),
            onImportClick: vi.fn(),
            onPasteSource: vi.fn(),
          },
          onSourceEdit,
        })}
      />,
    );

    const browseButton = await screen.findByTestId(
      "mermaid-empty-visual-templates",
    );
    fireEvent.click(browseButton);
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-gantt-release"),
    );

    await waitFor(() => {
      expect(onSourceEdit).toHaveBeenCalledWith(
        createMermaidSourceEditIntent(
          "gantt\n  title Release\n  dateFormat YYYY-MM-DD\n  section Build\n  Ship :2026-05-01, 2d",
          { preserveMode: true },
        ),
      );
    });
    view.unmount();

    const readonlyView = renderWithTemplateService(
      <MermaidBlockShell props={makeShellProps({ readonly: true })} />,
      { readingSnapshot: true },
    );
    expect(screen.queryByTestId("mermaid-shell-templates")).toBeNull();
    readonlyView.unmount();

    renderWithTemplateService(
      <MermaidBlockShell props={makeShellProps({ diagramType: "unknown" })} />,
    );
    expect(screen.queryByTestId("mermaid-shell-templates")).toBeNull();
  });

  test("MermaidEmbeddedTitle avoids empty padding strip when offline/empty and preserves mode on template recovery", async () => {
    const onSourceEdit = vi.fn();
    const emptyView = renderWithTemplateService(
      <MermaidEmbeddedTitle
        props={{
          diagramType: "gantt",
          onActionTargetChange: vi.fn(),
          onSourceEdit,
          onTitleChange: vi.fn(),
          placeholder: "Untitled",
          readonly: false,
          source: getMermaidInitialSource("gantt"),
          title: "",
          titlePresentation: { visible: false },
        }}
      />,
      { bundles: [] },
    );
    await waitFor(() => {
      expect(screen.queryByTestId("mermaid-shell-templates")).toBeNull();
    });
    const emptyTitleGroup = emptyView.container.querySelector<HTMLElement>(
      '[data-myoxus-ui-role="mermaid-embedded-title"]',
    );
    expect(emptyTitleGroup).toBeInstanceOf(HTMLElement);
    expect(emptyTitleGroup?.style.paddingInline).toBe("");
    expect(emptyTitleGroup?.style.paddingTop).toBe("");
    emptyView.unmount();

    const { listDiagramTemplates } = renderWithTemplateService(
      <MermaidEmbeddedTitle
        props={{
          diagramType: "gantt",
          onActionTargetChange: vi.fn(),
          onSourceEdit,
          onTitleChange: vi.fn(),
          placeholder: "Untitled",
          readonly: true,
          templateReadonly: false,
          source: "",
          title: "",
          titlePresentation: { visible: false },
        }}
      />,
    );

    const trigger = await screen.findByTestId("mermaid-shell-templates");
    expect(listDiagramTemplates).toHaveBeenCalledTimes(1);
    fireEvent.click(trigger);
    await waitFor(() => {
      expect(listDiagramTemplates).toHaveBeenCalledTimes(2);
    });
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-gantt-release"),
    );

    await waitFor(() => {
      expect(onSourceEdit).toHaveBeenCalledWith(
        createMermaidSourceEditIntent(
          "gantt\n  title Release\n  dateFormat YYYY-MM-DD\n  section Build\n  Ship :2026-05-01, 2d",
          { preserveMode: true },
        ),
      );
    });
  });
});
