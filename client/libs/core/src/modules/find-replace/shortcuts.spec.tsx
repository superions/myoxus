// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { useRegisterFindInPageCommands } from "@myoxus/core/components/hooks/myoxus/use-register-find-in-page-commands";
import {
  EditorScope,
  EditorService,
  type Editor,
} from "@myoxus/core/modules/editor";
import { FindInPageService } from "@myoxus/core/modules/find-in-page/services/find-in-page";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { Framework, FrameworkRoot, LiveData } from "@myoxus/infra";
import {
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
} from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { SurfaceBlockSchemaExtension } from "@virgultum/editor/blocks/surface";
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { FindReplaceService } from "./session";
import {
  captureSingleLineSelection,
  createDocumentFindHotkeyListener,
  shouldIgnoreFindHotkey,
} from "./shortcuts";

function createTestService() {
  const workspace = new TestWorkspace({ id: "shortcuts-test-ws" });
  workspace.meta.initialize();
  const doc = workspace.createDoc("doc-1");
  doc.load();
  const store = doc.getStore({
    extensions: [
      RootBlockSchemaExtension,
      SurfaceBlockSchemaExtension,
      NoteBlockSchemaExtension,
      ParagraphBlockSchemaExtension,
    ],
  });
  const rootId = store.addBlock("myoxus:page", { title: new Text("Doc") });
  store.addBlock("myoxus:surface", {}, rootId);
  const noteId = store.addBlock("myoxus:note", {}, rootId);
  store.addBlock("myoxus:paragraph", { text: new Text("alpha beta") }, noteId);

  const editor = {
    mode$: new LiveData<"page" | "edgeless">("page"),
    doc: {
      virgultumDoc: store,
      trash$: new LiveData<boolean>(false),
      journalDate$: new LiveData<string | null>(null),
    },
  } as unknown as Editor;

  const framework = new Framework();
  framework
    .scope(EditorScope)
    .service(EditorService, [EditorScope])
    .service(FindReplaceService, [EditorService]);

  const scope = framework.provider().createScope(EditorScope, { editor });
  const service = scope.get(FindReplaceService);
  return { scope, service };
}

function selectTextInNode(el: HTMLElement) {
  const range = document.createRange();
  range.selectNodeContents(el);
  const sel = window.getSelection()!;
  sel.removeAllRanges();
  sel.addRange(range);
}

describe("document find-replace shortcuts & Electron coexistence", () => {
  afterEach(() => {
    cleanup();
    document.body.innerHTML = "";
    window.getSelection()?.removeAllRanges();
    vi.restoreAllMocks();
  });

  test("captures single-line selection <= 200 chars and ignores multi-line or overly long selections", () => {
    const p = document.createElement("p");
    p.textContent = "needle";
    document.body.append(p);
    selectTextInNode(p);
    expect(captureSingleLineSelection()).toBe("needle");

    p.textContent = "line 1\nline 2";
    selectTextInNode(p);
    expect(captureSingleLineSelection()).toBeNull();

    p.textContent = "a".repeat(201);
    selectTextInNode(p);
    expect(captureSingleLineSelection()).toBeNull();

    // Captures selected single-line text from a code-block/caption <textarea>
    window.getSelection()?.removeAllRanges();
    const textarea = document.createElement("textarea");
    textarea.value = "const targetVar = 42;\nconst other = 1;";
    document.body.append(textarea);
    textarea.focus();
    textarea.setSelectionRange(6, 15);
    expect(captureSingleLineSelection()).toBe("targetVar");

    // Ignores textarea selection inside the Find & Replace panel itself
    const panel = document.createElement("div");
    panel.setAttribute("data-testid", "find-replace-panel");
    const panelInput = document.createElement("input");
    panelInput.value = "inside-panel";
    panel.append(panelInput);
    document.body.append(panel);
    panelInput.focus();
    panelInput.setSelectionRange(0, 6);
    expect(captureSingleLineSelection()).toBeNull();
  });

  test("handles Ctrl+F selection prefill, Ctrl+H Replace expansion, read-only notice, and modal/PDF non-hijacking", () => {
    const { scope, service } = createTestService();
    const showTransientTool = vi.fn();
    let isReadonly = false;

    const listener = createDocumentFindHotkeyListener({
      view: { showTransientTool },
      findReplace: service,
      isReadonly: () => isReadonly,
    });

    // Prefill selected text on Ctrl+F
    const p = document.createElement("p");
    p.textContent = "alpha";
    document.body.append(p);
    selectTextInNode(p);

    const findEvent = new KeyboardEvent("keydown", {
      key: "f",
      ctrlKey: true,
      cancelable: true,
      bubbles: true,
    });
    listener(findEvent);

    expect(findEvent.defaultPrevented).toBe(true);
    expect(showTransientTool).toHaveBeenCalledWith("find-replace");
    expect(service.query$.value).toBe("alpha");
    expect(service.replaceExpanded$.value).toBe(false);
    expect(service.focusRequest$.value.target).toBe("find");

    // Ctrl+H expands Replace and focuses Replace input because query is non-empty
    window.getSelection()?.removeAllRanges();
    const replaceEvent = new KeyboardEvent("keydown", {
      key: "h",
      ctrlKey: true,
      cancelable: true,
      bubbles: true,
    });
    listener(replaceEvent);
    expect(replaceEvent.defaultPrevented).toBe(true);
    expect(service.replaceExpanded$.value).toBe(true);
    expect(service.focusRequest$.value.target).toBe("replace");

    // Read-only doc shows quiet readonly notice instead of expanding Replace
    isReadonly = true;
    service.setReplaceExpanded(false);
    const roReplaceEvent = new KeyboardEvent("keydown", {
      key: "h",
      ctrlKey: true,
      shiftKey: true,
      cancelable: true,
      bubbles: true,
    });
    listener(roReplaceEvent);
    expect(roReplaceEvent.defaultPrevented).toBe(true);
    expect(service.replaceExpanded$.value).toBe(false);
    expect(service.readonlyNotice$.value).toBe(true);

    // Modal / PDF viewer guard ignores Ctrl+F BEFORE calling preventDefault
    const pdfViewer = document.createElement("div");
    pdfViewer.setAttribute("data-testid", "pdf-viewer");
    const pdfInput = document.createElement("input");
    pdfViewer.append(pdfInput);
    document.body.append(pdfViewer);

    const pdfEvent = new KeyboardEvent("keydown", {
      key: "f",
      ctrlKey: true,
      cancelable: true,
      bubbles: true,
    });
    Object.defineProperty(pdfEvent, "target", { value: pdfInput });
    expect(shouldIgnoreFindHotkey(pdfEvent)).toBe(true);
    showTransientTool.mockClear();
    listener(pdfEvent);
    expect(pdfEvent.defaultPrevented).toBe(false);
    expect(showTransientTool).not.toHaveBeenCalled();

    // An unrelated mounted PDF viewer must NOT block Ctrl+F when focus is in a document paragraph
    const docParaEvent = new KeyboardEvent("keydown", {
      key: "f",
      ctrlKey: true,
      cancelable: true,
      bubbles: true,
    });
    Object.defineProperty(docParaEvent, "target", { value: p });
    expect(shouldIgnoreFindHotkey(docParaEvent)).toBe(false);
    listener(docParaEvent);
    expect(docParaEvent.defaultPrevented).toBe(true);
    expect(showTransientTool).toHaveBeenCalledWith("find-replace");

    scope.dispose();
  });

  test("Electron useRegisterFindInPageCommands yields on document routes and works on non-doc routes", () => {
    const prevIsElectron = BUILD_CONFIG.isElectron;
    (BUILD_CONFIG as { isElectron: boolean }).isElectron = true;

    const findInPageFn = vi.fn();
    let isDoc = false;
    const isTrashDoc = false;

    const framework = new Framework();
    framework.service(
      FindInPageService,
      () =>
        ({
          findInPage: { findInPage: findInPageFn },
        }) as unknown as FindInPageService,
    );
    framework.service(
      GlobalContextService,
      () =>
        ({
          globalContext: {
            isDoc: { get: () => isDoc },
            isTrashDoc: { get: () => isTrashDoc },
          },
        }) as unknown as GlobalContextService,
    );

    function Harness() {
      useRegisterFindInPageCommands();
      return null;
    }

    const provider = framework.provider();
    render(
      <FrameworkRoot framework={provider}>
        <Harness />
      </FrameworkRoot>,
    );

    try {
      // Non-document route (/all): Electron FindInPagePopup handles Ctrl+F
      const nonDocEvent = new KeyboardEvent("keydown", {
        key: "f",
        ctrlKey: true,
        cancelable: true,
      });
      window.dispatchEvent(nonDocEvent);
      expect(nonDocEvent.defaultPrevented).toBe(true);
      expect(findInPageFn).toHaveBeenCalledTimes(1);

      // Active document route: Electron listener yields without calling preventDefault or opening FindInPagePopup
      isDoc = true;
      findInPageFn.mockClear();
      const docEvent = new KeyboardEvent("keydown", {
        key: "f",
        ctrlKey: true,
        cancelable: true,
      });
      window.dispatchEvent(docEvent);
      expect(docEvent.defaultPrevented).toBe(false);
      expect(findInPageFn).not.toHaveBeenCalled();

      // Open modal on non-doc route: also yields cleanly
      isDoc = false;
      const modal = document.createElement("div");
      modal.setAttribute("role", "dialog");
      modal.setAttribute("aria-modal", "true");
      document.body.append(modal);
      const modalEvent = new KeyboardEvent("keydown", {
        key: "f",
        ctrlKey: true,
        cancelable: true,
      });
      window.dispatchEvent(modalEvent);
      expect(modalEvent.defaultPrevented).toBe(false);
      expect(findInPageFn).not.toHaveBeenCalled();
    } finally {
      (BUILD_CONFIG as { isElectron: boolean }).isElectron = prevIsElectron;
    }
  });
});
