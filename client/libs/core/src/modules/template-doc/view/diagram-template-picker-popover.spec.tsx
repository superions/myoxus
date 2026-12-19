// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { getOrCreateI18n, I18nextProvider } from "@myoxus/i18n";
import { Framework, FrameworkRoot } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  TemplateDocService,
  type WorkspaceDiagramTemplateBundleDescriptor,
  type WorkspaceDiagramTemplateEntryDescriptor,
} from "../services/template-doc";
import { DiagramTemplatePickerPopover } from "./diagram-template-picker-popover";

vi.unmock("@myoxus/i18n");

function renderWithProviders(ui: ReactNode) {
  return render(
    <I18nextProvider i18n={getOrCreateI18n()}>
      <MyoxusUIProvider env="test">{ui}</MyoxusUIProvider>
    </I18nextProvider>,
  );
}

function makeEntry(
  overrides: Partial<WorkspaceDiagramTemplateEntryDescriptor> & {
    id: string;
    title: string;
  },
): WorkspaceDiagramTemplateEntryDescriptor {
  return {
    diagramType: "flowchart",
    category: "processes",
    complexity: "starter",
    description: "Template description",
    tags: [],
    sourceUrl: `/api/templates/revisions/rev-1/diagrams/${overrides.id}/source`,
    previewUrl: `/api/templates/revisions/rev-1/diagrams/${overrides.id}/preview`,
    bundleTemplateId: "bundle-starter",
    bundleSlug: "starter-pack",
    bundleRevisionId: "rev-1",
    bundleVersion: "1.0.0",
    bundleTitle: "Starter Pack",
    format: "mermaid",
    ...overrides,
  };
}

function makeBundle(
  overrides: Partial<WorkspaceDiagramTemplateBundleDescriptor> & {
    templateId: string;
    slug: string;
    title: string;
    templates: WorkspaceDiagramTemplateEntryDescriptor[];
  },
): WorkspaceDiagramTemplateBundleDescriptor {
  return {
    revisionId: "rev-1",
    version: "1.0.0",
    description: null,
    format: "mermaid",
    coverUrl: null,
    updatedAt: null,
    ...overrides,
  };
}

const STARTER_BUNDLE = makeBundle({
  templateId: "bundle-starter",
  slug: "starter-pack",
  title: "Starter Pack",
  templates: [
    makeEntry({
      id: "fc-onboarding",
      title: "Employee Onboarding",
      description: "Simple HR intake steps",
      diagramType: "flowchart",
      category: "processes",
      complexity: "starter",
      tags: ["hr", "intake"],
    }),
    makeEntry({
      id: "seq-oauth",
      title: "OAuth Token Exchange",
      description: "Authorization code sequence",
      diagramType: "sequenceDiagram",
      category: "software",
      complexity: "advanced",
      tags: ["auth", "security"],
      previewUrl: null,
    }),
  ],
});

const CUSTOM_BUNDLE = makeBundle({
  templateId: "bundle-org",
  slug: "acme-blueprints",
  revisionId: "rev-org-2",
  title: "Acme Blueprints",
  templates: [
    makeEntry({
      id: "er-billing",
      title: "Billing Ledger Schema",
      description: "Invoices and line items",
      diagramType: "erDiagram",
      category: "data",
      complexity: "advanced",
      tags: ["finance", "sql"],
      bundleTemplateId: "bundle-org",
      bundleSlug: "acme-blueprints",
      bundleRevisionId: "rev-org-2",
      bundleTitle: "Acme Blueprints",
    }),
  ],
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("DiagramTemplatePickerPopover", () => {
  test("filters by search, complexity, and category chips, shows multi-bundle headers, and resets filters", async () => {
    const onSelectTemplate = vi.fn();
    renderWithProviders(
      <DiagramTemplatePickerPopover
        open
        multiFamily
        providedTemplates={[STARTER_BUNDLE, CUSTOM_BUNDLE]}
        onSelectTemplate={onSelectTemplate}
        loadSource={vi.fn(async () => "flowchart TD\n  A-->B")}
      />,
    );

    // Multi-bundle headers appear when >1 bundle contributes matching templates.
    expect(
      await screen.findByTestId("diagram-template-bundle-header-starter-pack"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-bundle-header-acme-blueprints"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-card-fc-onboarding"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-card-seq-oauth"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-card-er-billing"),
    ).toBeInstanceOf(HTMLElement);

    // Complexity filter -> Starter leaves only the single Starter Pack entry (so bundle headers collapse).
    fireEvent.click(screen.getByTestId("diagram-template-complexity-starter"));
    expect(
      screen.getByTestId("diagram-template-card-fc-onboarding"),
    ).toBeInstanceOf(HTMLElement);
    expect(screen.queryByTestId("diagram-template-card-seq-oauth")).toBeNull();
    expect(screen.queryByTestId("diagram-template-card-er-billing")).toBeNull();
    expect(
      screen.queryByTestId("diagram-template-bundle-header-starter-pack"),
    ).toBeNull();

    // Complexity filter -> Advanced shows both Starter Pack & Acme Blueprints headers again.
    fireEvent.click(screen.getByTestId("diagram-template-complexity-advanced"));
    expect(
      screen.getByTestId("diagram-template-card-seq-oauth"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-card-er-billing"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-bundle-header-acme-blueprints"),
    ).toBeInstanceOf(HTMLElement);

    // Category chip -> Data narrows to Billing Ledger Schema.
    fireEvent.click(screen.getByTestId("diagram-template-category-data"));
    expect(
      screen.getByTestId("diagram-template-card-er-billing"),
    ).toBeInstanceOf(HTMLElement);
    expect(screen.queryByTestId("diagram-template-card-seq-oauth")).toBeNull();

    // Search with non-matching term reveals empty state with clear-filters button.
    const search = screen.getByTestId("diagram-template-search");
    fireEvent.change(search, { target: { value: "nonexistent-diagram-xyz" } });
    expect(screen.getByTestId("diagram-template-empty")).toBeInstanceOf(
      HTMLElement,
    );

    // Clicking Clear filters restores all 3 cards across both bundles.
    fireEvent.click(screen.getByTestId("diagram-template-clear-filters"));
    expect(
      screen.getByTestId("diagram-template-card-fc-onboarding"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-card-seq-oauth"),
    ).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("diagram-template-card-er-billing"),
    ).toBeInstanceOf(HTMLElement);
  });

  test("renders SVG preview image and falls back cleanly to family icon tile on load error", async () => {
    renderWithProviders(
      <DiagramTemplatePickerPopover
        open
        providedTemplates={[STARTER_BUNDLE]}
        onSelectTemplate={vi.fn()}
        loadSource={vi.fn(async () => "flowchart TD\n  A-->B")}
      />,
    );

    const cardWithPreview = await screen.findByTestId(
      "diagram-template-card-fc-onboarding",
    );
    const img = cardWithPreview.querySelector("img");
    expect(img).not.toBeNull();
    expect(img?.getAttribute("src")).toBe(
      "/api/templates/revisions/rev-1/diagrams/fc-onboarding/preview",
    );
    expect(img?.getAttribute("loading")).toBe("lazy");

    // Card without previewUrl renders fallback tile immediately.
    expect(
      screen.getByTestId("diagram-template-fallback-seq-oauth"),
    ).toBeInstanceOf(HTMLElement);

    // Trigger image error -> swaps seamlessly to fallback tile.
    fireEvent.error(img!);
    expect(
      await screen.findByTestId("diagram-template-fallback-fc-onboarding"),
    ).toBeInstanceOf(HTMLElement);
    expect(cardWithPreview.querySelector("img")).toBeNull();
  });

  test("applies directly without confirmation when hasExistingContent is false", async () => {
    const loadSource = vi.fn(async () => "flowchart TD\n  Start --> End");
    const onSelectTemplate = vi.fn();
    const onOpenChange = vi.fn();

    renderWithProviders(
      <DiagramTemplatePickerPopover
        triggerVariant="button"
        hasExistingContent={false}
        providedTemplates={[STARTER_BUNDLE]}
        loadSource={loadSource}
        onSelectTemplate={onSelectTemplate}
        onOpenChange={onOpenChange}
      />,
    );

    fireEvent.click(screen.getByTestId("diagram-template-picker-trigger"));
    const card = await screen.findByTestId(
      "diagram-template-card-fc-onboarding",
    );
    fireEvent.click(card);

    await waitFor(() => expect(onSelectTemplate).toHaveBeenCalledOnce());
    expect(loadSource).toHaveBeenCalledWith(
      expect.objectContaining({ id: "fc-onboarding" }),
      expect.any(AbortSignal),
    );
    expect(onSelectTemplate).toHaveBeenCalledWith({
      entry: expect.objectContaining({ id: "fc-onboarding" }),
      source: "flowchart TD\n  Start --> End",
    });
    expect(screen.queryByTestId("confirm-modal-confirm")).toBeNull();
    expect(onOpenChange).toHaveBeenLastCalledWith(false);
  });

  test("prompts with ConfirmModal (autoFocusConfirm=false) when hasExistingContent is true and supports cancel & confirm", async () => {
    const loadSource = vi.fn(async () => "flowchart TD\n  Replaced --> Done");
    const onSelectTemplate = vi.fn();

    renderWithProviders(
      <DiagramTemplatePickerPopover
        triggerVariant="button"
        hasExistingContent
        providedTemplates={[STARTER_BUNDLE]}
        loadSource={loadSource}
        onSelectTemplate={onSelectTemplate}
      />,
    );

    // First attempt: open picker, pick card, then Cancel in ConfirmModal.
    fireEvent.click(screen.getByTestId("diagram-template-picker-trigger"));
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-fc-onboarding"),
    );

    const confirmButton = await screen.findByTestId("confirm-modal-confirm");
    expect(confirmButton.getAttribute("data-autofocus")).toBeNull();
    expect(loadSource).not.toHaveBeenCalled();
    expect(onSelectTemplate).not.toHaveBeenCalled();

    const cancelButton = screen.getByTestId("confirm-modal-cancel");
    fireEvent.click(cancelButton);
    await waitFor(() =>
      expect(screen.queryByTestId("confirm-modal-confirm")).toBeNull(),
    );
    expect(loadSource).not.toHaveBeenCalled();
    expect(onSelectTemplate).not.toHaveBeenCalled();

    // Second attempt: open picker, pick card, then Confirm replacement.
    fireEvent.click(screen.getByTestId("diagram-template-picker-trigger"));
    fireEvent.click(
      await screen.findByTestId("diagram-template-card-fc-onboarding"),
    );

    const replaceButton = await screen.findByTestId("confirm-modal-confirm");
    expect(within(replaceButton).getByText("Replace")).toBeInstanceOf(
      HTMLElement,
    );
    fireEvent.click(replaceButton);

    await waitFor(() => expect(onSelectTemplate).toHaveBeenCalledOnce());
    expect(loadSource).toHaveBeenCalledOnce();
    expect(onSelectTemplate).toHaveBeenCalledWith({
      entry: expect.objectContaining({ id: "fc-onboarding" }),
      source: "flowchart TD\n  Replaced --> Done",
    });
    await waitFor(() =>
      expect(screen.queryByTestId("confirm-modal-confirm")).toBeNull(),
    );
  });

  test("resets search query when closed and reopened", async () => {
    const loadSource = vi.fn(async () => "flowchart TD\n  Start --> End");
    renderWithProviders(
      <DiagramTemplatePickerPopover
        triggerVariant="button"
        providedTemplates={[STARTER_BUNDLE]}
        loadSource={loadSource}
        onSelectTemplate={vi.fn()}
      />,
    );

    const trigger = screen.getByTestId("diagram-template-picker-trigger");
    fireEvent.click(trigger);
    const search = await screen.findByTestId("diagram-template-search");
    fireEvent.change(search, { target: { value: "onboarding" } });
    expect(screen.queryByTestId("diagram-template-card-seq-oauth")).toBeNull();

    fireEvent.click(
      await screen.findByTestId("diagram-template-card-fc-onboarding"),
    );
    await waitFor(() =>
      expect(screen.queryByTestId("diagram-template-search")).toBeNull(),
    );

    fireEvent.click(trigger);
    const reopenedSearch = (await screen.findByTestId(
      "diagram-template-search",
    )) as HTMLInputElement;
    expect(reopenedSearch.value).toBe("");
    expect(
      await screen.findByTestId("diagram-template-card-seq-oauth"),
    ).toBeInstanceOf(HTMLElement);
  });

  test("hides trigger when hideWhenEmpty is enabled and zero templates exist", () => {
    renderWithProviders(
      <DiagramTemplatePickerPopover
        hideWhenEmpty
        providedTemplates={[]}
        onSelectTemplate={vi.fn()}
      />,
    );

    expect(screen.queryByTestId("diagram-template-picker-trigger")).toBeNull();
  });

  test("blocks synchronous double-click on a template card so loadSource and onSelectTemplate fire once", async () => {
    let resolveSource!: (source: string) => void;
    const loadSource = vi.fn(
      () =>
        new Promise<string>((resolve) => {
          resolveSource = resolve;
        }),
    );
    const onSelectTemplate = vi.fn();

    renderWithProviders(
      <DiagramTemplatePickerPopover
        open
        providedTemplates={[STARTER_BUNDLE]}
        loadSource={loadSource}
        onSelectTemplate={onSelectTemplate}
      />,
    );

    const card = await screen.findByTestId(
      "diagram-template-card-fc-onboarding",
    );
    fireEvent.click(card);
    fireEvent.click(card);

    expect(loadSource).toHaveBeenCalledTimes(1);
    expect(onSelectTemplate).not.toHaveBeenCalled();

    resolveSource("flowchart TD\n  Once --> Done");
    await waitFor(() => expect(onSelectTemplate).toHaveBeenCalledTimes(1));
  });

  test("aborts in-flight direct source load when the popover is dismissed", async () => {
    let capturedSignal: AbortSignal | undefined;
    let resolveSource!: (source: string) => void;
    const loadSource = vi.fn(
      (
        _entry: WorkspaceDiagramTemplateEntryDescriptor,
        signal?: AbortSignal,
      ) => {
        capturedSignal = signal;
        return new Promise<string>((resolve) => {
          resolveSource = resolve;
        });
      },
    );
    const onSelectTemplate = vi.fn();

    const view = renderWithProviders(
      <DiagramTemplatePickerPopover
        open
        providedTemplates={[STARTER_BUNDLE]}
        loadSource={loadSource}
        onSelectTemplate={onSelectTemplate}
      />,
    );

    fireEvent.click(
      await screen.findByTestId("diagram-template-card-fc-onboarding"),
    );
    expect(loadSource).toHaveBeenCalledTimes(1);
    expect(capturedSignal?.aborted).toBe(false);

    // Dismiss popover while direct load is in-flight.
    view.rerender(
      <I18nextProvider i18n={getOrCreateI18n()}>
        <MyoxusUIProvider env="test">
          <DiagramTemplatePickerPopover
            open={false}
            providedTemplates={[STARTER_BUNDLE]}
            loadSource={loadSource}
            onSelectTemplate={onSelectTemplate}
          />
        </MyoxusUIProvider>
      </I18nextProvider>,
    );

    expect(capturedSignal?.aborted).toBe(true);

    // Late resolution after abort must not invoke onSelectTemplate.
    resolveSource("flowchart TD\n  Late --> Ignored");
    await Promise.resolve();
    expect(onSelectTemplate).not.toHaveBeenCalled();
  });

  test("performs stale-while-revalidate silent refresh on reopen without flashing loading skeletons", async () => {
    let resolveSecondFetch!: (
      bundles: WorkspaceDiagramTemplateBundleDescriptor[],
    ) => void;
    const listDiagramTemplates = vi
      .fn()
      .mockResolvedValueOnce([STARTER_BUNDLE])
      .mockImplementationOnce(
        () =>
          new Promise<WorkspaceDiagramTemplateBundleDescriptor[]>((resolve) => {
            resolveSecondFetch = resolve;
          }),
      );
    const loadDiagramTemplateSource = vi.fn(
      async () => "flowchart TD\n  Start --> End",
    );
    const framework = new Framework();
    framework.service(TemplateDocService, {
      listDiagramTemplates,
      loadDiagramTemplateSource,
    } as unknown as TemplateDocService);

    render(
      <FrameworkRoot framework={framework.provider()}>
        <I18nextProvider i18n={getOrCreateI18n()}>
          <MyoxusUIProvider env="test">
            <DiagramTemplatePickerPopover
              triggerVariant="button"
              multiFamily
              onSelectTemplate={vi.fn()}
            />
          </MyoxusUIProvider>
        </I18nextProvider>
      </FrameworkRoot>,
    );

    const trigger = screen.getByTestId("diagram-template-picker-trigger");

    // First open loads initial bundle list.
    fireEvent.click(trigger);
    expect(
      await screen.findByTestId("diagram-template-card-fc-onboarding"),
    ).toBeInstanceOf(HTMLElement);
    expect(listDiagramTemplates).toHaveBeenCalledTimes(1);

    // Close and reopen -> triggers silent background refresh while keeping existing cards rendered.
    fireEvent.click(trigger);
    await waitFor(() =>
      expect(screen.queryByTestId("diagram-template-search")).toBeNull(),
    );

    fireEvent.click(trigger);
    await waitFor(() => expect(listDiagramTemplates).toHaveBeenCalledTimes(2));
    expect(
      screen.getByTestId("diagram-template-card-fc-onboarding"),
    ).toBeInstanceOf(HTMLElement);
    expect(screen.queryByTestId("diagram-template-loading")).toBeNull();

    // Newly published bundle arrives and renders seamlessly.
    resolveSecondFetch([STARTER_BUNDLE, CUSTOM_BUNDLE]);
    expect(
      await screen.findByTestId("diagram-template-card-er-billing"),
    ).toBeInstanceOf(HTMLElement);
  });

  test("suppresses initial-load flash when hideWhenEmpty is enabled", async () => {
    let resolveFetch!: (
      bundles: WorkspaceDiagramTemplateBundleDescriptor[],
    ) => void;
    const listDiagramTemplates = vi.fn(
      () =>
        new Promise<WorkspaceDiagramTemplateBundleDescriptor[]>((resolve) => {
          resolveFetch = resolve;
        }),
    );
    const framework = new Framework();
    framework.service(TemplateDocService, {
      listDiagramTemplates,
      loadDiagramTemplateSource: vi.fn(),
    } as unknown as TemplateDocService);

    render(
      <FrameworkRoot framework={framework.provider()}>
        <I18nextProvider i18n={getOrCreateI18n()}>
          <MyoxusUIProvider env="test">
            <DiagramTemplatePickerPopover
              hideWhenEmpty
              onSelectTemplate={vi.fn()}
            />
          </MyoxusUIProvider>
        </I18nextProvider>
      </FrameworkRoot>,
    );

    // Trigger stays hidden while the initial load is still pending.
    expect(screen.queryByTestId("diagram-template-picker-trigger")).toBeNull();

    resolveFetch([STARTER_BUNDLE]);
    expect(
      await screen.findByTestId("diagram-template-picker-trigger"),
    ).toBeInstanceOf(HTMLElement);
  });
});
