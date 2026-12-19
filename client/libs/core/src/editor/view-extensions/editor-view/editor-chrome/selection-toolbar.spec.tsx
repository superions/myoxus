// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// @vitest-environment happy-dom

import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { I18nextProvider, getOrCreateI18n } from "@myoxus/i18n";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  EdgelessFrameManagerIdentifier,
  PresentTool,
} from "@virgultum/editor/blocks/frame";
import { EdgelessLegacySlotIdentifier } from "@virgultum/editor/blocks/surface";
import {
  DefaultEditorI18nService,
  EditPropsStore,
  interpolateEditorMessage,
  presentToolbarActions,
  ToolbarContext,
  ViewportElementProvider,
} from "@virgultum/core/services";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { DiagramTemplatePackProviderIdentifier } from "@virgultum/editor/widgets/edgeless-toolbar";
import { createHighlightActionGroup } from "../../../../../../../../virgultum/editor/all/src/blocks/root/configs/root-toolbar";
import { signal } from "@preact/signals-core";
import { Subject } from "rxjs";
import { afterEach, expect, it, vi } from "vitest";
import de from "../../../../../../i18n/src/resources/de.json";
import fr from "../../../../../../i18n/src/resources/fr.json";
import { EditorFramePanel } from "../../../../desktop/pages/workspace/detail-page/sidecards/frames/panel";
import { EditorFrameNavigator } from "./frame-navigator";
import { EditorFrameOrder } from "./frame-order";
import { EditorPresentationToolbar } from "./presentation-toolbar";
import { EditorCanvasTool } from "./canvas-toolbar";
import { renderControl } from "./selection-toolbar";
import { SelectionActions } from "./selection-toolbar/block-actions";
import {
  buildMermaidEdgelessToolbarMenuItems,
  buildMermaidSeniorTool,
} from "../../../../../../../../virgultum/editor/blocks/mermaid/src/edgeless-toolbar/mermaid-edgeless-toolbar";

vi.unmock("@myoxus/i18n");
afterEach(cleanup);

// Highlight localization coverage follows the actual native consuming renderer.
it("localizes mounted highlight choices without translating the saved CSS value", async () => {
  const locale$ = signal<"de" | "fr">("de");
  const locales = { de, fr };
  const i18n = new DefaultEditorI18nService({
    locale$,
    translate: ({ key, values }) =>
      interpolateEditorMessage(
        (locales[locale$.value] as Record<string, string>)[key] ?? key,
        values,
      ),
  });
  const styles: unknown[] = [];
  const chain = {
    pipe(_command: unknown, input?: { styles?: unknown }) {
      if (input?.styles) styles.push(input.styles);
      return chain;
    },
    try(build: (chain: unknown) => unknown) {
      build(chain);
      return chain;
    },
    run: () => [true, {}],
  };
  const context = Object.create(ToolbarContext.prototype) as ToolbarContext;
  Object.defineProperties(context, {
    std: { value: { getOptional: () => i18n } },
    chain: { value: chain },
  });
  const actions = () =>
    presentToolbarActions([createHighlightActionGroup().actions[0]], context);
  const view = () => (
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <SelectionActions actions={actions()} renderControl={renderControl} />
      </I18nextProvider>
    </MyoxusUIProvider>
  );
  const mounted = render(view());
  fireEvent.click(screen.getByRole("button"));
  expect(
    (
      await screen.findByRole("menuitem", {
        name: de["com.myoxus.editor.table.color.red"],
      })
    ).textContent,
  ).toContain(de["com.myoxus.editor.table.color.red"]);
  locale$.value = "fr";
  mounted.rerender(view());
  fireEvent.click(
    await screen.findByRole("menuitem", {
      name: fr["com.myoxus.editor.table.color.red"],
    }),
  );
  expect(styles.length).toBeGreaterThan(0);
  for (const value of styles)
    expect(value).toEqual({
      color: "var(--myoxus-text-highlight-foreground-red)",
    });
});

it("suppresses trailing click after drag-reorder in EditorFrameNavigator and guards IME rename", () => {
  const select = vi.fn();
  const reorderFrames = vi.fn();
  const renameFrame = vi.fn();
  const enterPresentationMode = vi.fn();
  const createSlideFrame = vi.fn();
  const snapshot = {
    frames: [
      {
        id: "frame-1",
        index: 0,
        presentationIndex: "a0",
        title: "Frame 1",
        selected: true,
        xywh: "[0,0,400,300]",
        elementCount: 0,
      },
      {
        id: "frame-2",
        index: 1,
        presentationIndex: "a1",
        title: "Frame 2",
        selected: true,
        xywh: "[500,0,400,300]",
        elementCount: 3,
      },
    ],
    selectedIds: ["frame-1", "frame-2"],
    readonly: false,
    settings: { darkBackground: true, fillScreen: false, hideToolbar: false },
  };
  const controller = {
    subscribe: () => () => {},
    getSnapshot: () => snapshot,
    mountPreview: () => () => {},
    select,
    clearSelection: vi.fn(),
    fitFrame: vi.fn(),
    renameFrame,
    reorderFrames,
    createSlideFrame,
    enterPresentationMode,
  };

  render(
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <EditorFrameNavigator
          controller={controller as never}
          emptyLabel="Empty"
        />
      </I18nextProvider>
    </MyoxusUIProvider>,
  );

  // Live slide item-count metadata on cards.
  expect(screen.getByText("Empty slide")).toBeTruthy();
  expect(screen.getByText("3 items")).toBeTruthy();

  // Per-card "Present from this slide" button must stay isolated from select & drag.
  const presentSlideButtons = screen.getAllByTestId(
    "frame-navigator-present-slide",
  );
  fireEvent.mouseDown(presentSlideButtons[1], { button: 0 });
  fireEvent.click(presentSlideButtons[1]);
  expect(enterPresentationMode).toHaveBeenCalledWith("frame-2");
  expect(select).not.toHaveBeenCalled();

  const list = screen.getByTestId("frame-navigator-list");
  list.getBoundingClientRect = () => new DOMRect(0, 0, 280, 400);
  const cards = list.querySelectorAll<HTMLElement>("[data-frame-id]");
  cards[0].getBoundingClientRect = () => new DOMRect(0, 0, 280, 180);
  cards[1].getBoundingClientRect = () => new DOMRect(0, 190, 280, 180);
  const triggers = screen.getAllByTestId("frame-preview-trigger");
  const firstPreviewHost = triggers[0];

  fireEvent.mouseDown(firstPreviewHost, {
    button: 0,
    clientX: 50,
    clientY: 50,
  });
  fireEvent.mouseMove(document, { clientX: 50, clientY: 120 });
  expect(screen.getByTestId("frame-drag-ghost")).toBeTruthy();
  expect(screen.getByTestId("frame-drag-count").textContent).toBe("2");
  // Drop feedback uses shared DropIndicator rather than raw transform Box.
  expect(list.querySelector(".myoxus-dnd-edge-line")).toBeTruthy();
  expect(screen.queryByTestId("frame-insert-indicator")).toBeNull();

  fireEvent.mouseUp(document);
  // Trailing browser click right after drag-end mouseup must NOT deselect!
  fireEvent.click(firstPreviewHost);
  expect(select).not.toHaveBeenCalled();
  expect(reorderFrames).toHaveBeenCalledOnce();

  // Safari/WebKit IME composition guard on inline rename
  fireEvent.doubleClick(screen.getByText("Frame 1"));
  const input = screen.getByDisplayValue("Frame 1");
  fireEvent.compositionStart(input);
  fireEvent.keyDown(input, { key: "Enter" });
  expect(renameFrame).not.toHaveBeenCalled();
  fireEvent.compositionEnd(input);
  fireEvent.keyDown(input, { key: "Enter" });
  expect(renameFrame).toHaveBeenCalledWith("frame-1", "Frame 1");
});

it("disables Presentation and offers a 1-click 16:9 Add slide CTA when EditorFramePanel has zero frames", () => {
  const createFrameOnViewportCenter = vi.fn(() => null);
  const blockUpdated = new Subject();
  const serviceMap = new Map<unknown, unknown>([
    [
      EdgelessFrameManagerIdentifier,
      {
        createFrameOnViewportCenter,
        resolveFrameContents: () => [],
      },
    ],
    [
      EditPropsStore,
      {
        getStorage: () => undefined,
        setStorage: vi.fn(),
      },
    ],
  ]);
  const emptyEditableHost = {
    store: {
      id: "empty-doc",
      readonly: false,
      getBlocksByFlavour: () => [],
      getModelsByFlavour: () => [],
      slots: { blockUpdated },
    },
    std: {
      get: (id: unknown) => serviceMap.get(id),
      getOptional: (id: unknown) => serviceMap.get(id),
    },
  };

  render(
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <EditorFramePanel editor={emptyEditableHost as never} />
      </I18nextProvider>
    </MyoxusUIProvider>,
  );

  expect(screen.getByTestId("frame-panel-count").textContent).toBe("0 slides");
  const presentationButton = screen.getByTestId(
    "context-presentation-button",
  ) as HTMLButtonElement;
  expect(presentationButton.disabled).toBe(true);

  const addSlideButton = screen.getByTestId("frame-navigator-add-slide");
  fireEvent.click(addSlideButton);
  expect(createFrameOnViewportCenter).toHaveBeenCalledWith([1600, 900]);
});

it("renders Layout Picker (<layout-id>.webp) and Deck Design switcher (cover.webp) in EditorFramePanel", async () => {
  const blockUpdated = new Subject<{
    type: string;
    flavour: string;
    id: string;
  }>();
  const addBlock = vi.fn(() => "frame-new");
  const updateBlock = vi.fn();
  const captureSync = vi.fn();
  const transact = vi.fn((fn: () => void) => fn());
  const surfaceModel = {
    id: "surf-1",
    flavour: "myoxus:surface",
    props: {
      presentationDeckMeta: { templateId: "myoxus-clean-16x9" },
    },
    addElement: vi.fn(() => "el-new"),
    deleteElement: vi.fn(),
    getElementById: vi.fn(),
    elementAdded: new Subject(),
    elementRemoved: new Subject(),
    elementUpdated: new Subject(),
  };
  const serviceMap = new Map<unknown, unknown>([
    [
      EditPropsStore,
      {
        getStorage: () => undefined,
        setStorage: vi.fn(),
      },
    ],
  ]);
  const host = {
    store: {
      id: "deck-doc",
      readonly: false,
      getBlocksByFlavour: (flavour: string) =>
        flavour === "myoxus:surface" ? [{ model: surfaceModel }] : [],
      getModelsByFlavour: (flavour: string) =>
        flavour === "myoxus:surface" ? [surfaceModel] : [],
      getBlock: () => undefined,
      addBlock,
      updateBlock,
      captureSync,
      transact,
      slots: { blockUpdated },
    },
    std: {
      get: (id: unknown) => serviceMap.get(id),
      getOptional: (id: unknown) => serviceMap.get(id),
    },
  };

  const templates = [
    {
      templateId: "tpl-clean",
      slug: "myoxus-clean-16x9",
      revisionId: "rev-clean",
      version: "1.0.0",
      title: "Myoxus Clean 16:9",
      description: null,
      category: "presentations",
      tags: ["presentation"],
      aspectRatio: "16:9",
      slideSize: { width: 1280, height: 720 },
      theme: {
        primaryFont: "Inter",
        headingFont: "Inter",
        background: "#ffffff",
        foreground: "#0f172a",
        accent: "#2563eb",
        palette: ["#2563eb"],
      },
      coverUrl: "/api/templates/revisions/rev-clean/preview",
      layoutsUrl: "/api/templates/revisions/rev-clean/layouts",
      layouts: [
        {
          id: "title",
          role: "title",
          title: "Title Slide",
          previewUrl:
            "/api/templates/revisions/rev-clean/layouts/title/preview",
        },
        {
          id: "content",
          role: "content",
          title: "Content Slide",
          previewUrl:
            "/api/templates/revisions/rev-clean/layouts/content/preview",
        },
      ],
      updatedAt: null,
    },
  ];

  const loadTemplatePayload = vi.fn(async () => ({
    deckMeta: {
      templateId: "myoxus-clean-16x9",
      templateVersion: "1.0.0",
      aspectRatio: "16:9" as const,
      slideSize: { width: 1280, height: 720 },
    },
    layouts: [
      {
        id: "title",
        role: "title",
        title: "Title Slide",
        width: 1280,
        height: 720,
        background: "#ffffff",
        elements: [],
      },
      {
        id: "content",
        role: "content",
        title: "Content Slide",
        width: 1280,
        height: 720,
        background: "#ffffff",
        elements: [],
      },
    ],
  }));

  render(
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <EditorFramePanel
          editor={host as never}
          presentationTemplates={templates}
          loadTemplatePayload={loadTemplatePayload}
        />
      </I18nextProvider>
    </MyoxusUIProvider>,
  );

  // Open Layout Picker popover and verify <layout-id>.webp thumbnail + click action.
  fireEvent.click(screen.getByTestId("frame-panel-layout-picker-trigger"));
  const contentOption = await screen.findByTestId(
    "frame-layout-option-content",
  );
  const layoutImg = screen.getByAltText("Content Slide") as HTMLImageElement;
  expect(layoutImg.getAttribute("src")).toBe(
    "/api/templates/revisions/rev-clean/layouts/content/preview",
  );
  fireEvent.click(contentOption);
  await waitFor(() => {
    expect(loadTemplatePayload).toHaveBeenCalledTimes(1);
    expect(addBlock).toHaveBeenCalledWith(
      "myoxus:frame",
      expect.objectContaining({ slideLayout: "content" }),
      "surf-1",
    );
  });

  // Open Deck Design popover and verify cover.webp + Active badge + atomic switch.
  fireEvent.click(screen.getByTestId("frame-panel-deck-design-trigger"));
  const designOption = await screen.findByTestId(
    "frame-design-option-myoxus-clean-16x9",
  );
  const coverImg = screen.getByAltText("Myoxus Clean 16:9") as HTMLImageElement;
  expect(coverImg.getAttribute("src")).toBe(
    "/api/templates/revisions/rev-clean/preview",
  );
  expect(designOption.textContent).toContain("Active");
  fireEvent.click(designOption);
  await waitFor(() => {
    expect(updateBlock).toHaveBeenCalledWith(
      surfaceModel,
      expect.objectContaining({
        presentationDeckMeta: expect.objectContaining({
          templateId: "myoxus-clean-16x9",
        }),
      }),
    );
  });
});

it("supports active highlighting and read-only click-to-jump without drag handles in EditorFrameOrder", () => {
  const move = vi.fn();
  const select = vi.fn();

  render(
    <MyoxusUIProvider>
      <EditorFrameOrder
        controls={{
          items: [
            { id: "f-1", title: "Cover" },
            { id: "f-2", title: "Agenda" },
          ],
          activeId: "f-1",
          embedded: true,
          readonly: true,
          move,
          select,
        }}
      />
    </MyoxusUIProvider>,
  );

  const list = screen.getByTestId("presentation-frame-order-list");
  const firstRow = list.querySelector<HTMLElement>(
    '[data-frame-order-id="f-1"]',
  )!;
  const secondRow = list.querySelector<HTMLElement>(
    '[data-frame-order-id="f-2"]',
  )!;

  expect(firstRow.getAttribute("data-active")).toBe("true");
  expect(firstRow.getAttribute("draggable")).toBe("false");
  expect(list.querySelector('[data-myoxus-ui-role="drag-handle"]')).toBeNull();

  fireEvent.click(secondRow);
  expect(select).toHaveBeenCalledWith("f-2");
});

it("defaults presentBlackBackground to true, syncs Fill screen live, and allows readonly slide jumping in EditorPresentationToolbar", () => {
  const storage = new Map<string, unknown>();
  const setViewportByBound = vi.fn();
  const navigatorSettingUpdated = new Subject<{
    blackBackground?: boolean;
    fillScreen?: boolean;
    hideToolbar?: boolean;
  }>();
  const navigatorFrameChanged = new Subject<unknown>();
  const fullScreenToggled = new Subject<void>();
  const blockUpdated = new Subject<unknown>();

  const frames = [
    {
      id: "frame-a",
      xywh: "[0,0,1600,900]",
      props: { title: { toString: () => "Slide One" } },
    },
    {
      id: "frame-b",
      xywh: "[1800,0,1600,900]",
      props: { title: { toString: () => "Slide Two" } },
    },
  ];
  const currentToolOption$ = signal({
    toolType: PresentTool,
    options: { mode: "fit" as const },
  });
  const currentTool$ = signal({ activatedOption: undefined });
  const serviceMap = new Map<unknown, unknown>([
    [
      GfxControllerIdentifier,
      {
        selection: { selectedElements: [] },
        tool: {
          currentToolOption$,
          currentTool$,
          setTool: vi.fn(),
        },
        viewport: {
          viewportBounds: { w: 1440, h: 900 },
          setViewportByBound,
        },
      },
    ],
    [
      EdgelessFrameManagerIdentifier,
      {
        frames,
        refreshLegacyFrameOrder: vi.fn(),
      },
    ],
    [
      EditPropsStore,
      {
        getStorage: (key: string) => storage.get(key),
        setStorage: (key: string, value: unknown) => storage.set(key, value),
      },
    ],
    [
      EdgelessLegacySlotIdentifier,
      {
        navigatorSettingUpdated,
        navigatorFrameChanged,
        fullScreenToggled,
      },
    ],
    [
      ViewportElementProvider,
      {
        viewportElement: document.createElement("div"),
      },
    ],
  ]);

  const edgeless = {
    host: {},
    store: {
      readonly: true,
      captureSync: vi.fn(),
      slots: { blockUpdated },
    },
    std: {
      get: (id: unknown) => serviceMap.get(id),
      getOptional: (id: unknown) => serviceMap.get(id),
    },
    bindHotKey: () => () => {},
  };

  const settingEvents: Array<{
    blackBackground?: boolean;
    fillScreen?: boolean;
    hideToolbar?: boolean;
  }> = [];
  const sub = navigatorSettingUpdated.subscribe((evt) =>
    settingEvents.push(evt),
  );

  const { rerender } = render(
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <EditorPresentationToolbar
          presentation={{
            edgeless: edgeless as never,
            frameMenuShow: true,
            settingMenuShow: true,
            setFrameMenuShow: vi.fn(),
            setSettingMenuShow: vi.fn(),
          }}
        />
      </I18nextProvider>
    </MyoxusUIProvider>,
  );

  try {
    // 1. Unified default: Dark/Black background starts ON (true) even when storage is unset.
    const darkBgToggle = screen.getByRole("checkbox", {
      name: /Black background|Dark background/i,
    }) as HTMLInputElement;
    expect(darkBgToggle.checked).toBe(true);

    // 2. Fill screen toggle updates EditPropsStore, broadcasts slot, and re-fits active slide immediately.
    setViewportByBound.mockClear();
    const fillScreenToggle = screen.getByRole("checkbox", {
      name: /Fill screen/i,
    }) as HTMLInputElement;
    expect(fillScreenToggle.checked).toBe(false);
    fireEvent.click(fillScreenToggle);
    expect(storage.get("presentFillScreen")).toBe(true);
    expect(settingEvents).toContainEqual({ fillScreen: true });
    expect(setViewportByBound).toHaveBeenCalledTimes(1);

    // 3. Readonly mode keeps Frame order popover open and lets clicking Slide Two jump directly.
    const orderList = screen.getByTestId("presentation-frame-order-list");
    const slideTwoItem = orderList.querySelector<HTMLElement>(
      '[data-frame-order-id="frame-b"]',
    )!;
    expect(slideTwoItem.getAttribute("draggable")).toBe("false");
    setViewportByBound.mockClear();
    fireEvent.click(slideTwoItem);
    expect(setViewportByBound).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("presentation-frame-title").textContent).toBe(
      "Slide Two",
    );

    // 4. Activating PresentTool with `startFrameId` selects that slide even after
    //    `ToolController.setTool` clears `gfx.selection.selectedElements`.
    act(() => {
      currentToolOption$.value = {
        toolType: PresentTool,
        options: { mode: "fit" as const, startFrameId: "frame-a" } as never,
      };
    });
    expect(screen.getByTestId("presentation-frame-title").textContent).toBe(
      "Slide One",
    );
    act(() => {
      currentToolOption$.value = {
        toolType: PresentTool,
        options: { mode: "fit" as const, startFrameId: "frame-b" } as never,
      };
    });
    expect(screen.getByTestId("presentation-frame-title").textContent).toBe(
      "Slide Two",
    );

    // Rerender check ensures toolbar remains stable.
    rerender(
      <MyoxusUIProvider>
        <I18nextProvider i18n={getOrCreateI18n()}>
          <EditorPresentationToolbar
            presentation={{
              edgeless: edgeless as never,
              frameMenuShow: false,
              settingMenuShow: false,
              setFrameMenuShow: vi.fn(),
              setSettingMenuShow: vi.fn(),
            }}
          />
        </I18nextProvider>
      </MyoxusUIProvider>,
    );
    expect(screen.getByTestId("presentation-frame-title").textContent).toBe(
      "Slide Two",
    );
  } finally {
    sub.unsubscribe();
  }
});

it("renders Diagram templates through the uniform Canvas dock MenuTrigger without CSS scale overrides", async () => {
  const block = {
    store: { readonly: false },
    std: {
      getOptional: () => undefined,
      provider: { getAll: () => new Map() },
    },
  };
  const built = buildMermaidSeniorTool({
    block: block as never,
    gfx: {} as never,
    closeActivePopover: vi.fn(),
  });
  expect(built.content.type).toBe("control");
  if (built.content.type !== "control") return;

  expect(built.content.controls.action.icon).toBe("DiagramIcon");
  expect(built.content.controls.nativeArtwork).toBeUndefined();
  expect(built.content.controls.artworkBounds).toBeUndefined();

  render(
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <EditorCanvasTool
          action={{
            id: "canvas-template",
            icon: "LayoutTemplateIcon",
            label: "Template",
            disabled: false,
          }}
          expanded={false}
        />
        <EditorCanvasTool {...built.content.controls} />
      </I18nextProvider>
    </MyoxusUIProvider>,
  );

  const templateBtn = screen.getByTestId("canvas-template");
  const diagramBtn = screen.getByTestId(
    "myoxus-mermaid-edgeless-toolbar-button",
  );
  // Both render through MenuTrigger (leading 20×20 icon + trailing chevron, zero CSS scale hacks).
  expect(diagramBtn.tagName).toBe("BUTTON");
  expect(diagramBtn.querySelectorAll("svg").length).toBe(
    templateBtn.querySelectorAll("svg").length,
  );
  expect(diagramBtn.querySelectorAll("svg").length).toBe(2);
  expect(diagramBtn.innerHTML).not.toContain("scale(");

  fireEvent.click(diagramBtn);
  expect(
    (await screen.findByRole("menuitem", { name: "Processes" })).tagName,
  ).toBeDefined();
});

it("reads managed Edgeless Diagram templates from DiagramTemplatePackProviderIdentifier and supports tag search", () => {
  const runBpmn = vi.fn();
  const runFlowchart = vi.fn();
  const gfx = { viewport: {} };

  // Without provider (or empty pack), the managed submenu is omitted cleanly.
  const emptyBlock = {
    store: { readonly: false },
    std: {
      get: () => gfx,
      getOptional: () => undefined,
      provider: { getAll: () => new Map(), getOptional: () => undefined },
    },
  };
  const withoutPack = buildMermaidEdgelessToolbarMenuItems(emptyBlock as never);
  expect(withoutPack.some((item) => item.id === "mermaid-template-pack")).toBe(
    false,
  );

  // With managed Mermaid + BPMN entries registered via DI, renders submenu & supports label/tag search.
  const provider = {
    getTemplates: () => [
      {
        id: "starter-fc-approval",
        label: "Approval Workflow",
        category: "processes" as const,
        description: "Multi-step review flow",
        tags: ["governance", "intake"],
        run: runFlowchart,
      },
      {
        id: "starter-bpmn-escalation",
        label: "Service Escalation",
        category: "processes" as const,
        description: "BPMN 2.0 incident path",
        tags: ["sla", "bpmn"],
        run: runBpmn,
      },
    ],
  };
  const populatedBlock = {
    store: { readonly: false },
    std: {
      get: (token: unknown) =>
        token === GfxControllerIdentifier ? gfx : undefined,
      getOptional: (token: unknown) =>
        token === DiagramTemplatePackProviderIdentifier ? provider : undefined,
      provider: {
        getAll: () => new Map(),
        getOptional: (token: unknown) =>
          token === DiagramTemplatePackProviderIdentifier
            ? provider
            : undefined,
      },
    },
  };

  const topLevel = buildMermaidEdgelessToolbarMenuItems(
    populatedBlock as never,
  );
  const packSubmenu = topLevel.find(
    (item) => item.id === "mermaid-template-pack",
  );
  expect(packSubmenu?.label).toBe("Diagram templates");
  expect(packSubmenu?.control?.type).toBe("menu");
  if (packSubmenu?.control?.type === "menu") {
    expect(packSubmenu.control.items.map((item) => item.label)).toEqual([
      "Approval Workflow",
      "Service Escalation",
    ]);
    packSubmenu.control.items[1]?.run?.({} as never, {} as never);
    expect(runBpmn).toHaveBeenCalledWith({ block: populatedBlock, gfx });
  }

  // Query search matches managed templates by tag as well as label.
  const byTag = buildMermaidEdgelessToolbarMenuItems(
    populatedBlock as never,
    "sla",
  );
  expect(byTag.map((item) => item.label)).toEqual(["Service Escalation"]);
  const byLabel = buildMermaidEdgelessToolbarMenuItems(
    populatedBlock as never,
    "approval",
  );
  expect(byLabel.map((item) => item.label)).toEqual(["Approval Workflow"]);

  // Large template packs (>12 entries) group by category so submenus never overflow the viewport.
  const largeProvider = {
    getTemplates: () =>
      Array.from({ length: 14 }, (_, idx) => ({
        id: `tpl-${idx}`,
        label: `Template ${idx}`,
        category: (idx % 2 === 0 ? "processes" : "software") as
          "processes" | "software",
        run: runFlowchart,
      })),
  };
  const largeBlock = {
    store: { readonly: false },
    std: {
      get: (token: unknown) =>
        token === GfxControllerIdentifier ? gfx : undefined,
      getOptional: (token: unknown) =>
        token === DiagramTemplatePackProviderIdentifier
          ? largeProvider
          : undefined,
      provider: {
        getAll: () => new Map(),
        getOptional: (token: unknown) =>
          token === DiagramTemplatePackProviderIdentifier
            ? largeProvider
            : undefined,
      },
    },
  };
  const groupedPack = buildMermaidEdgelessToolbarMenuItems(
    largeBlock as never,
  ).find((item) => item.id === "mermaid-template-pack");
  expect(groupedPack?.control?.type).toBe("menu");
  if (groupedPack?.control?.type === "menu") {
    expect(groupedPack.control.items.map((item) => item.id)).toEqual([
      "mermaid-template-pack-category-processes",
      "mermaid-template-pack-category-software",
    ]);
  }
});

it("skips hidden slides on stepping, supports all-hidden fallback, and toggles Presenter Notes overlay in EditorPresentationToolbar", async () => {
  const storage = new Map<string, unknown>();
  const setViewportByBound = vi.fn();
  const navigatorSettingUpdated = new Subject<{
    blackBackground?: boolean;
    fillScreen?: boolean;
    hideToolbar?: boolean;
  }>();
  const navigatorFrameChanged = new Subject<unknown>();
  const fullScreenToggled = new Subject<void>();
  const blockUpdated = new Subject<unknown>();

  const frames = [
    {
      id: "s-1",
      xywh: "[0,0,1280,720]",
      props: {
        title: { toString: () => "Cover" },
        notes: { toString: () => "Welcome everyone" },
        hidden: false,
        presentationIndex: "a0",
      },
    },
    {
      id: "s-2",
      xywh: "[1440,0,1280,720]",
      props: {
        title: { toString: () => "Backup Data" },
        notes: { toString: () => "Deep dive appendix" },
        hidden: true,
        presentationIndex: "a1",
      },
    },
    {
      id: "s-3",
      xywh: "[2880,0,1280,720]",
      props: {
        title: { toString: () => "Next Steps" },
        notes: { toString: () => "" },
        hidden: false,
        presentationIndex: "a2",
      },
    },
  ];

  const currentToolOption$ = signal({
    toolType: PresentTool,
    options: { mode: "fit" as const },
  });
  const serviceMap = new Map<unknown, unknown>([
    [
      GfxControllerIdentifier,
      {
        tool: {
          currentToolOption$,
          currentTool$: signal(null),
          setTool: vi.fn(),
        },
        selection: { selectedElements: [] },
        viewport: {
          viewportBounds: { w: 1280, h: 720 },
          setViewportByBound,
        },
      },
    ],
    [
      EdgelessFrameManagerIdentifier,
      {
        get frames() {
          return frames;
        },
        refreshLegacyFrameOrder: vi.fn(),
      },
    ],
    [
      EditPropsStore,
      {
        getStorage: (key: string) => storage.get(key),
        setStorage: (key: string, value: unknown) => storage.set(key, value),
      },
    ],
    [
      EdgelessLegacySlotIdentifier,
      { navigatorSettingUpdated, navigatorFrameChanged, fullScreenToggled },
    ],
    [ViewportElementProvider, { viewportElement: document.body }],
  ]);

  const edgeless = {
    host: document.createElement("div"),
    store: {
      readonly: false,
      captureSync: vi.fn(),
      slots: { blockUpdated },
    },
    std: {
      get: (id: unknown) => serviceMap.get(id),
      getOptional: (id: unknown) => serviceMap.get(id),
    },
    bindHotKey: () => () => {},
  };

  render(
    <MyoxusUIProvider>
      <I18nextProvider i18n={getOrCreateI18n()}>
        <EditorPresentationToolbar
          presentation={{
            edgeless: edgeless as never,
            frameMenuShow: true,
            settingMenuShow: false,
            setFrameMenuShow: vi.fn(),
            setSettingMenuShow: vi.fn(),
          }}
        />
      </I18nextProvider>
    </MyoxusUIProvider>,
  );

  // Starts on Cover (1 / 2 visible) and displays hidden eye-off icon on Backup Data.
  expect(screen.getByTestId("presentation-frame-title").textContent).toBe(
    "Cover",
  );
  expect(screen.getByTestId("presentation-frame-count").textContent).toBe(
    "1 / 2",
  );
  expect(screen.getAllByTestId("frame-order-hidden-icon")).toHaveLength(1);

  // Toggle Presenter Notes overlay -> shows Cover's notes.
  fireEvent.click(screen.getByTestId("presentation-speaker-notes"));
  expect(
    (await screen.findByTestId("presentation-speaker-notes-body")).textContent,
  ).toBe("Welcome everyone");

  // Next automatically skips hidden s-2 and lands directly on s-3 (2 / 2).
  fireEvent.click(screen.getByTestId("presentation-next"));
  expect(screen.getByTestId("presentation-frame-title").textContent).toBe(
    "Next Steps",
  );
  expect(screen.getByTestId("presentation-frame-count").textContent).toBe(
    "2 / 2",
  );
  expect(
    screen.getByTestId("presentation-speaker-notes-body").textContent,
  ).toBe("No speaker notes for this slide.");

  // Direct click-to-jump in EditorFrameOrder still jumps to hidden s-2 and shows its notes.
  fireEvent.click(
    screen
      .getByTestId("presentation-frame-order-list")
      .querySelector('[data-frame-order-id="s-2"]')!,
  );
  expect(screen.getByTestId("presentation-frame-title").textContent).toBe(
    "Backup Data",
  );
  expect(screen.getByTestId("presentation-current-hidden-badge")).toBeTruthy();
  expect(
    screen.getByTestId("presentation-speaker-notes-body").textContent,
  ).toBe("Deep dive appendix");

  // All-hidden fallback: marking every frame hidden must never deadlock stepping.
  frames[0].props.hidden = true;
  frames[2].props.hidden = true;
  fireEvent.click(screen.getByTestId("presentation-next"));
  expect(screen.getByTestId("presentation-frame-title").textContent).toBe(
    "Next Steps",
  );
});
