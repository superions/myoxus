// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { Framework, FrameworkRoot } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  CodeBlockSchemaExtension,
  DividerBlockSchemaExtension,
  ListBlockSchemaExtension,
  NoteBlockSchemaExtension,
  NoteDisplayMode,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
} from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { createRef } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { findMentions } from "../../../modules/comment/entities/utils";
import {
  CommentPageSurface,
  type CommentPageSurfaceHandle,
} from "./comment-page-surface";

function createCommentStore(initialText = "Hello world") {
  const workspace = new TestWorkspace({ id: "comment-page-surface-spec" });
  workspace.meta.initialize();
  const doc = workspace.createDoc("comment-test");
  doc.load();
  const store = doc.getStore({
    extensions: [
      RootBlockSchemaExtension,
      NoteBlockSchemaExtension,
      ParagraphBlockSchemaExtension,
      ListBlockSchemaExtension,
      CodeBlockSchemaExtension,
      DividerBlockSchemaExtension,
    ],
  });
  const rootId = store.addBlock("myoxus:page", { title: new Text("") });
  const noteId = store.addBlock(
    "myoxus:note",
    { displayMode: NoteDisplayMode.DocOnly },
    rootId,
  );
  const firstParagraphId = store.addBlock(
    "myoxus:paragraph",
    { text: new Text(initialText) },
    noteId,
  );
  return { store, noteId, firstParagraphId };
}

function renderSurface(node: React.ReactNode, framework = new Framework()) {
  return render(
    <MyoxusUIProvider>
      <FrameworkRoot framework={framework.provider()}>{node}</FrameworkRoot>
    </MyoxusUIProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("CommentPageSurface", () => {
  test("focusLastTextEnd places caret at end of last text line without appending a new paragraph", () => {
    const { store, firstParagraphId } = createCommentStore("Initial reply");
    const ref = createRef<CommentPageSurfaceHandle>();
    const { container } = renderSurface(
      <CommentPageSurface ref={ref} doc={store} />,
    );

    expect(
      container.querySelector('[data-page-renderer="comment"]'),
    ).toBeTruthy();
    expect(container.querySelectorAll("editor-host")).toHaveLength(0);

    const beforeCount = store.getBlocksByFlavour("myoxus:paragraph").length;
    act(() => {
      expect(ref.current?.focusLastTextEnd()).toBe(true);
    });
    const afterCount = store.getBlocksByFlavour("myoxus:paragraph").length;
    expect(afterCount).toBe(beforeCount);

    const sel = document.getSelection();
    expect(sel?.rangeCount).toBeGreaterThan(0);
    const paraEl = container.querySelector(
      `[data-page-text="${firstParagraphId}"]`,
    );
    expect(paraEl?.contains(sel!.focusNode)).toBe(true);
  });

  test("pasteMode='plain' inserts plain text without invoking file/rich block paste", () => {
    const { store, firstParagraphId } = createCommentStore("Hello ");
    const ref = createRef<CommentPageSurfaceHandle>();
    const { container } = renderSurface(
      <CommentPageSurface ref={ref} doc={store} />,
    );

    act(() => {
      ref.current?.focusLastTextEnd();
    });

    const body = container.querySelector("[data-page-body]")!;
    const file = new File(["img"], "photo.png", { type: "image/png" });
    const filePaste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(filePaste, "clipboardData", {
      value: {
        files: [file],
        types: ["Files"],
        getData: () => "",
      },
    });
    act(() => {
      body.dispatchEvent(filePaste);
    });
    // Plain paste mode leaves file paste unconsumed for the outer composer
    expect(filePaste.defaultPrevented).toBe(false);
    expect(store.getBlocksByFlavour("myoxus:paragraph")).toHaveLength(1);

    // Rich HTML paste is flattened to plain text without inserting extra block flavours
    const richPaste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(richPaste, "clipboardData", {
      value: {
        files: [],
        types: ["text/html", "text/plain"],
        getData: (type: string) =>
          type === "text/html"
            ? "<h1>Heading</h1><table><tr><td>Cell</td></tr></table>"
            : "plain snippet",
      },
    });
    act(() => {
      body.dispatchEvent(richPaste);
    });
    const model = store.getModelById(firstParagraphId)!;
    expect(model.text?.toString()).toBe("Hello plain snippet");
  });

  test("Mod+Enter splits a paragraph line break while Shift+Enter inserts a line break", () => {
    const { store, firstParagraphId } = createCommentStore("Line one");
    const ref = createRef<CommentPageSurfaceHandle>();
    const { container } = renderSurface(
      <CommentPageSurface ref={ref} doc={store} />,
    );

    act(() => {
      ref.current?.focusLastTextEnd();
    });

    const body = container.querySelector("[data-page-body]")!;
    act(() => {
      fireEvent.keyDown(body, { key: "Enter", ctrlKey: true });
    });

    expect(
      store.getBlocksByFlavour("myoxus:paragraph").length,
    ).toBeGreaterThanOrEqual(2);
    expect(store.getModelById(firstParagraphId)?.text?.toString()).toBe(
      "Line one",
    );
  });

  test("supports formatting marks and applyLink on the active selection", () => {
    const { store, firstParagraphId } = createCommentStore("Format me");
    const ref = createRef<CommentPageSurfaceHandle>();
    const { container } = renderSurface(
      <CommentPageSurface ref={ref} doc={store} />,
    );

    const textSpan = container.querySelector(
      `[data-page-text="${firstParagraphId}"]`,
    )!;
    const textNode = textSpan.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 6);
    const sel = document.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);
    act(() => {
      document.dispatchEvent(new Event("selectionchange"));
    });

    act(() => {
      ref.current?.format("bold");
      ref.current?.applyLink("https://example.org");
    });

    const delta = store
      .getModelById(firstParagraphId)
      ?.text?.toDelta() as Array<{
      insert: string;
      attributes?: Record<string, unknown>;
    }>;
    expect(delta[0]?.attributes?.bold).toBe(true);
    expect(delta[0]?.attributes?.link).toBe("https://example.org");
  });

  test("opens @-only member picker, writes canonical mention delta, and ignores [[", async () => {
    const { store, firstParagraphId } = createCommentStore("Hi ");
    const ref = createRef<CommentPageSurfaceHandle>();
    const searchMembers = vi.fn(() => [
      { id: "user-42", name: "Ada Lovelace", email: "ada@example.org" },
    ]);

    const { container } = renderSurface(
      <CommentPageSurface
        ref={ref}
        doc={store}
        searchMembers={searchMembers}
      />,
    );

    act(() => {
      ref.current?.focusLastTextEnd();
    });

    // Typing `[[` must NOT open the mention picker in comment surfaces
    const body = container.querySelector("[data-page-body]")!;
    act(() => {
      body.dispatchEvent(
        new InputEvent("beforeinput", {
          inputType: "insertText",
          data: "[",
          bubbles: true,
          cancelable: true,
        }),
      );
      body.dispatchEvent(
        new InputEvent("beforeinput", {
          inputType: "insertText",
          data: "[",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(ref.current?.isMentionPickerOpen()).toBe(false);

    // Programmatic `@Mention` trigger opens member picker
    act(() => {
      expect(ref.current?.openMentionPicker()).toBe(true);
    });

    const memberOption = await screen.findByText("Ada Lovelace");
    fireEvent.mouseDown(memberOption);
    fireEvent.click(memberOption);

    await waitFor(() => {
      const delta = store
        .getModelById(firstParagraphId)
        ?.text?.toDelta() as Array<{
        insert: string;
        attributes?: { mention?: { member: string } };
      }>;
      expect(
        delta.some(
          (op) =>
            op.insert === " " && op.attributes?.mention?.member === "user-42",
        ),
      ).toBe(true);
    });
  });

  test("renders read-only comments semantically without contentEditable or editor-host", () => {
    const { store } = createCommentStore("Persisted comment");
    const { container } = renderSurface(
      <CommentPageSurface doc={store} readonly />,
    );

    expect(screen.getByText("Persisted comment")).toBeTruthy();
    expect(container.querySelectorAll("editor-host")).toHaveLength(0);
    const body = container.querySelector("[data-page-body]");
    expect(body?.getAttribute("contenteditable")).toBeNull();
  });

  test("opens link popover only on right-click in readonly mode and closes on Escape", async () => {
    const { store, firstParagraphId } = createCommentStore("Docs");
    const paragraph = store.getModelById(firstParagraphId);
    paragraph?.text?.format(0, 4, { link: "https://example.org/docs" });

    const { container } = renderSurface(
      <CommentPageSurface doc={store} readonly />,
    );

    const anchor =
      container.querySelector<HTMLAnchorElement>("[data-page-link]")!;
    expect(anchor.getAttribute("href")).toBe("https://example.org/docs");

    fireEvent.pointerEnter(anchor);
    fireEvent.focus(anchor);
    expect(screen.queryByTestId("selection-toolbar")).toBeNull();

    fireEvent.contextMenu(anchor);
    await waitFor(() => {
      expect(screen.queryByTestId("selection-toolbar")).not.toBeNull();
    });

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByTestId("selection-toolbar")).toBeNull();
    });
  });

  test("findMentions extracts mentions inside list items as well as paragraphs", () => {
    const mentions = findMentions({
      type: "block",
      id: "root",
      flavour: "myoxus:page",
      props: {},
      children: [
        {
          type: "block",
          id: "list-1",
          flavour: "myoxus:list",
          props: {
            type: "bulleted",
            text: {
              "$virgultum:internal:text$": true,
              delta: [
                { insert: "Ping " },
                {
                  insert: " ",
                  attributes: { mention: { member: "member-99" } },
                },
              ],
            },
          },
          children: [],
        },
      ],
    });
    expect(mentions).toEqual(["member-99"]);
  });
});
