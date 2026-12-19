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
  getMermaidInitialSource,
  type MermaidProductDiagramType,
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
import { DiagramStudioShell } from "./shell";

vi.unmock("@myoxus/i18n");

const FLOWCHART_BUNDLE: WorkspaceDiagramTemplateBundleDescriptor = {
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
      id: "fc-approval",
      diagramType: "flowchart",
      category: "processes",
      complexity: "starter",
      title: "Approval workflow",
      description: "Submit, review, and publish",
      tags: ["workflow"],
      sourceUrl: "/api/templates/revisions/rev-1/diagrams/fc-approval/source",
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

function renderWithTemplateService(
  ui: ReactNode,
  options?: {
    bundles?: readonly WorkspaceDiagramTemplateBundleDescriptor[];
    loadSource?: (entry: unknown) => Promise<string>;
  },
) {
  const listDiagramTemplates = vi.fn(
    async () => options?.bundles ?? [FLOWCHART_BUNDLE],
  );
  const loadDiagramTemplateSource = vi.fn(
    options?.loadSource ??
      (async () => "flowchart TD\n  Start([Submit]) --> Done([Publish])"),
  );
  const framework = new Framework();
  framework.service(TemplateDocService, {
    listDiagramTemplates,
    loadDiagramTemplateSource,
  } as unknown as TemplateDocService);

  return {
    listDiagramTemplates,
    loadDiagramTemplateSource,
    ...render(
      <FrameworkRoot framework={framework.provider()}>
        <I18nextProvider i18n={getOrCreateI18n()}>
          <MyoxusUIProvider env="test">{ui}</MyoxusUIProvider>
        </I18nextProvider>
      </FrameworkRoot>,
    ),
  };
}

function makeShellProps(overrides?: {
  diagramType?: MermaidProductDiagramType;
  source?: string;
  readonly?: boolean;
  showBlankHint?: boolean;
  onLoadTemplate?: (source: string) => boolean | void | Promise<boolean | void>;
  onOpenSharedPopover?: () => void;
}) {
  const diagramType = overrides?.diagramType ?? "flowchart";
  return {
    ariaLabel: "Flowchart toolbar",
    toolbarTestId: "flowchart-authoring-toolbar",
    testIdPrefix: "flowchart",
    readonly: overrides?.readonly ?? false,
    canUndo: false,
    canRedo: false,
    onUndo: vi.fn(),
    onRedo: vi.fn(),
    source: overrides?.source ?? getMermaidInitialSource(diagramType),
    onApplySource: vi.fn(() => ({ ok: true as const })),
    diagramType,
    onLoadTemplate: overrides?.onLoadTemplate ?? vi.fn(),
    onExportMmd: vi.fn(),
    onExportSvg: vi.fn(),
    onFit: vi.fn(),
    primaryTools: null,
    secondaryTools: null,
    showBlankHint: overrides?.showBlankHint,
    onOpenSharedPopover: overrides?.onOpenSharedPopover ?? vi.fn(),
  };
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("DiagramStudioShell managed template picker", () => {
  test("hides templates trigger cleanly when TemplateDocService is unavailable or empty", async () => {
    const view = render(
      <I18nextProvider i18n={getOrCreateI18n()}>
        <MyoxusUIProvider env="test">
          <DiagramStudioShell {...makeShellProps()} />
        </MyoxusUIProvider>
      </I18nextProvider>,
    );
    expect(screen.queryByTestId("flowchart-ribbon-templates")).toBeNull();
    view.unmount();

    renderWithTemplateService(<DiagramStudioShell {...makeShellProps()} />, {
      bundles: [],
    });
    await waitFor(() => {
      expect(screen.queryByTestId("flowchart-ribbon-templates")).toBeNull();
    });
  });

  test("applies managed template directly on canonical blank source and notifies shared popover handler", async () => {
    const onLoadTemplate = vi.fn();
    const onOpenSharedPopover = vi.fn();
    const { listDiagramTemplates } = renderWithTemplateService(
      <DiagramStudioShell
        {...makeShellProps({ onLoadTemplate, onOpenSharedPopover })}
      />,
    );

    const trigger = await screen.findByTestId("flowchart-ribbon-templates");
    expect(listDiagramTemplates).toHaveBeenCalledWith(
      expect.objectContaining({
        format: "mermaid",
        diagramType: "flowchart",
      }),
    );

    fireEvent.click(trigger);
    expect(onOpenSharedPopover).toHaveBeenCalledTimes(1);

    const card = await screen.findByTestId("diagram-template-card-fc-approval");
    fireEvent.click(card);

    await waitFor(() => {
      expect(onLoadTemplate).toHaveBeenCalledWith(
        "flowchart TD\n  Start([Submit]) --> Done([Publish])",
      );
    });
    expect(screen.queryByRole("dialog", { name: /replace/i })).toBeNull();
  });

  test("applies managed template directly on titled blank source with frontmatter", async () => {
    const onLoadTemplate = vi.fn();
    renderWithTemplateService(
      <DiagramStudioShell
        {...makeShellProps({
          source: "---\ntitle: Flowchart\n---\nflowchart TD\n",
          onLoadTemplate,
        })}
      />,
    );

    fireEvent.click(await screen.findByTestId("flowchart-ribbon-templates"));
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-fc-approval"),
    );

    await waitFor(() => {
      expect(onLoadTemplate).toHaveBeenCalledWith(
        "flowchart TD\n  Start([Submit]) --> Done([Publish])",
      );
    });
    expect(screen.queryByTestId("confirm-modal-confirm")).toBeNull();
  });

  test("prompts confirmation before replacing non-blank diagram source", async () => {
    const onLoadTemplate = vi.fn();
    renderWithTemplateService(
      <DiagramStudioShell
        {...makeShellProps({
          source: "flowchart TD\n  A[Custom] --> B[Work]",
          onLoadTemplate,
        })}
      />,
    );

    fireEvent.click(await screen.findByTestId("flowchart-ribbon-templates"));
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-fc-approval"),
    );

    expect(onLoadTemplate).not.toHaveBeenCalled();
    const confirmButton = await screen.findByTestId("confirm-modal-confirm");
    fireEvent.click(confirmButton);

    await waitFor(() => {
      expect(onLoadTemplate).toHaveBeenCalledWith(
        "flowchart TD\n  Start([Submit]) --> Done([Publish])",
      );
    });
  });

  test("protects subgraph-only or non-blank source with confirmation even when showBlankHint is true", async () => {
    const onLoadTemplate = vi.fn(() => true);
    renderWithTemplateService(
      <DiagramStudioShell
        {...makeShellProps({
          source: "flowchart TD\n  subgraph G[Group]\n  end\n",
          showBlankHint: true,
          onLoadTemplate,
        })}
      />,
    );

    fireEvent.click(await screen.findByTestId("flowchart-ribbon-templates"));
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-fc-approval"),
    );

    expect(onLoadTemplate).not.toHaveBeenCalled();
    expect(await screen.findByTestId("confirm-modal-confirm")).toBeInstanceOf(
      HTMLElement,
    );
  });

  test("surfaces an error alert and keeps popover open when onLoadTemplate returns false", async () => {
    const onLoadTemplate = vi.fn(() => false);
    renderWithTemplateService(
      <DiagramStudioShell {...makeShellProps({ onLoadTemplate })} />,
    );

    fireEvent.click(await screen.findByTestId("flowchart-ribbon-templates"));
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-fc-approval"),
    );

    await waitFor(() => {
      expect(onLoadTemplate).toHaveBeenCalledTimes(1);
    });
    expect(
      await screen.findByTestId("diagram-template-apply-error"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-picker-popover"),
    ).toBeInstanceOf(HTMLElement);
  });
});
