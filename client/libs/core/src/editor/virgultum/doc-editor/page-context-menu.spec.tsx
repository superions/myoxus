// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { SUPPORTED_LANGUAGES } from "@myoxus/i18n";
import { Framework, FrameworkRoot } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
} from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { AIProvider } from "../../ai/engine";
import { PageContextMenu } from "./page-context-menu";
import type { PageInteraction } from "./page-interaction";

let deDict: Record<string, string> = {};

vi.mock("@myoxus/i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/i18n")>();
  return {
    ...actual,
    useI18n: () =>
      new Proxy(
        {},
        {
          get: (_target, key) => (params?: Record<string, string>) => {
            let value = deDict[String(key)] ?? String(key);
            if (params) {
              for (const [k, v] of Object.entries(params)) {
                value = value.replace(`{{${k}}}`, v);
              }
            }
            return value;
          },
        },
      ),
  };
});

async function loadGermanDict() {
  if (Object.keys(deDict).length > 0) return;
  const loaded =
    typeof SUPPORTED_LANGUAGES.de.resource === "function"
      ? (await SUPPORTED_LANGUAGES.de.resource()).default
      : SUPPORTED_LANGUAGES.de.resource;
  deDict = loaded as Record<string, string>;
}

afterEach(() => {
  cleanup();
  AIProvider.slots.requestOpenWithChat.next(null);
  AIProvider.slots.requestSendWithChat.next(null);
  vi.restoreAllMocks();
});

function createPageStore(text = "Absatz im Dokument") {
  const workspace = new TestWorkspace({ id: "page-context-menu-spec" });
  workspace.storeExtensions = [
    RootBlockSchemaExtension,
    NoteBlockSchemaExtension,
    ParagraphBlockSchemaExtension,
  ];
  workspace.meta.initialize();
  const doc = workspace.createDoc("page-ctx-doc");
  doc.load();
  const store = doc.getStore();
  const rootId = store.addBlock("myoxus:page", { title: new Text("Titel") });
  const noteId = store.addBlock("myoxus:note", {}, rootId);
  const paraId = store.addBlock(
    "myoxus:paragraph",
    { text: new Text(text) },
    noteId,
  );
  return { store, paraId };
}

function createStubController(selectedText = ""): PageInteraction {
  return {
    selectedText: () => selectedText,
    selectedTextSelection: () => null,
    alignment: () => "left",
    markActive: () => false,
    restore: vi.fn(),
    ensureContextBlock: vi.fn(),
    selectAllBody: vi.fn(() => true),
    copyContext: vi.fn(async () => true),
    copyContextAsMarkdown: vi.fn(async () => true),
    cutContext: vi.fn(async () => true),
    pastePlainText: vi.fn(() => true),
    duplicateBlockOrSelection: vi.fn(() => true),
    deleteBlockOrSelection: vi.fn(() => true),
    convertSelectedBlocks: vi.fn(),
    format: vi.fn(),
    align: vi.fn(),
    replaceSelectionWithLinkedDoc: vi.fn(),
  } as unknown as PageInteraction;
}

describe("PageContextMenu", () => {
  test("renders localized German editor and structured AI menu items and dispatches Ask AI with block context", async () => {
    await loadGermanDict();
    const { store, paraId } = createPageStore("Wichtiger Projektkontext");
    const controller = createStubController("");
    const dismiss = vi.fn();
    const framework = new Framework().provider();

    const { getByRole, getByText } = render(
      <FrameworkRoot framework={framework}>
        <MyoxusUIProvider>
          <PageContextMenu
            page={store}
            controller={controller}
            anchor={{ x: 240, y: 180, blockId: paraId }}
            readonly={false}
            enableAI={true}
            canComment={false}
            dismiss={dismiss}
            changed={vi.fn()}
            onOpenLink={vi.fn()}
            onOpenDocumentFields={vi.fn()}
          />
        </MyoxusUIProvider>
      </FrameworkRoot>,
    );

    const menu = getByRole("menu");
    expect(menu.getAttribute("aria-label")).toBe("Dokumentmenü");

    // General editor actions
    for (const label of [
      "Ausschneiden",
      "Kopieren",
      "Einfügen",
      "Alles auswählen",
      "Umwandeln",
      "Formatieren",
      "Inhalt einfügen",
      "Duplizieren",
      "Löschen",
      "KI fragen",
      "Prüfen & erklären",
      "Text bearbeiten",
      "Schreiben & entwerfen",
    ]) {
      expect(getByText(label).tagName).toBeDefined();
    }

    fireEvent.click(getByText("KI fragen"));
    expect(dismiss).toHaveBeenCalledTimes(1);
    expect(AIProvider.slots.requestOpenWithChat.value).toMatchObject({
      docId: store.id,
      mode: "page",
      autoSelect: false,
      context: {
        quote: "Wichtiger Projektkontext",
        markdown: "Wichtiger Projektkontext",
      },
    });
    expect(AIProvider.slots.requestOpenWithChat.value?.input).toBeUndefined();
  });

  test("restricts readonly mode to Copy and Select all and hides AI when disabled", async () => {
    await loadGermanDict();
    const { store, paraId } = createPageStore("Nur Lesen");
    const controller = createStubController("Nur Lesen");
    const framework = new Framework().provider();

    const readonlyView = render(
      <FrameworkRoot framework={framework}>
        <MyoxusUIProvider>
          <PageContextMenu
            page={store}
            controller={controller}
            anchor={{ x: 200, y: 160, blockId: paraId }}
            readonly={true}
            enableAI={true}
            canComment={true}
            dismiss={vi.fn()}
            changed={vi.fn()}
            onOpenLink={vi.fn()}
            onOpenDocumentFields={vi.fn()}
          />
        </MyoxusUIProvider>
      </FrameworkRoot>,
    );

    expect(readonlyView.getByText("Kopieren").tagName).toBeDefined();
    expect(readonlyView.getByText("Alles auswählen").tagName).toBeDefined();
    expect(readonlyView.queryByText("Ausschneiden")).toBeNull();
    expect(readonlyView.queryByText("Umwandeln")).toBeNull();
    expect(readonlyView.queryByText("KI fragen")).toBeNull();
    expect(readonlyView.queryByText("Löschen")).toBeNull();
    readonlyView.unmount();

    const noAIView = render(
      <FrameworkRoot framework={framework}>
        <MyoxusUIProvider>
          <PageContextMenu
            page={store}
            controller={controller}
            anchor={{ x: 200, y: 160, blockId: paraId }}
            readonly={false}
            enableAI={false}
            canComment={false}
            dismiss={vi.fn()}
            changed={vi.fn()}
            onOpenLink={vi.fn()}
            onOpenDocumentFields={vi.fn()}
          />
        </MyoxusUIProvider>
      </FrameworkRoot>,
    );

    expect(noAIView.getByText("Umwandeln").tagName).toBeDefined();
    expect(noAIView.getByText("Duplizieren").tagName).toBeDefined();
    expect(noAIView.queryByText("KI fragen")).toBeNull();
    expect(noAIView.queryByText("Schreiben & entwerfen")).toBeNull();
  });

  test("dismisses via capture-phase outside pointerdown while ignoring submenu content", async () => {
    await loadGermanDict();
    const { store, paraId } = createPageStore();
    const controller = createStubController("Kontext");
    const framework = new Framework().provider();
    const dismiss = vi.fn();

    const view = render(
      <FrameworkRoot framework={framework}>
        <MyoxusUIProvider>
          <button
            type="button"
            data-testid="outside-bubble-stopper"
            onPointerDown={(event) => event.stopPropagation()}
          >
            Outside
          </button>
          <div
            data-myoxus-ui-role="menu-sub-content"
            data-testid="submenu-node"
          >
            Submenu
          </div>
          <PageContextMenu
            page={store}
            controller={controller}
            anchor={{ x: 200, y: 160, blockId: paraId }}
            readonly={false}
            enableAI={false}
            canComment={false}
            dismiss={dismiss}
            changed={vi.fn()}
            onOpenLink={vi.fn()}
            onOpenDocumentFields={vi.fn()}
          />
        </MyoxusUIProvider>
      </FrameworkRoot>,
    );

    fireEvent.pointerDown(view.getByTestId("submenu-node"));
    expect(dismiss).not.toHaveBeenCalled();

    fireEvent.pointerDown(view.getByTestId("outside-bubble-stopper"));
    expect(dismiss).toHaveBeenCalledTimes(1);
  });
});
