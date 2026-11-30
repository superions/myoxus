// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
/** @vitest-environment happy-dom */

import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { MyoxusUIProvider } from "./provider";
import { RichTextInput } from "./rich-text";
import {
  canonicalRichTextDocument,
  deleteSelection,
  normalizeRichTextLinkHref,
} from "./rich-text/model";

const labels = {
  boldControlLabel: "Bold",
  italicControlLabel: "Italic",
  strikeControlLabel: "Strikethrough",
  codeControlLabel: "Inline code",
  linkControlLabel: "Add link",
  unlinkControlLabel: "Remove link",
  undoControlLabel: "Undo",
  redoControlLabel: "Redo",
  linkEditorInputLabel: "Link URL",
  linkEditorInputPlaceholder: "https://example.com/",
  linkEditorSave: "Save",
};

function getEditableSurface(): HTMLElement {
  const surface = document.querySelector<HTMLElement>(
    '[data-myoxus-ui-role="input:rich-text"] [contenteditable]',
  );
  if (!surface) {
    throw new Error("RichTextInput editable surface is not mounted");
  }
  return surface;
}

function pasteClipboard(
  target: HTMLElement,
  payload: { plain?: string; html?: string },
) {
  fireEvent.paste(target, {
    clipboardData: {
      files: [],
      getData: (type: string) => {
        if (type === "text/html") return payload.html ?? "";
        if (type === "text/plain") return payload.plain ?? "";
        return "";
      },
      items: [],
      types: [
        ...(payload.html ? ["text/html"] : []),
        ...(payload.plain ? ["text/plain"] : []),
      ],
    },
  });
}

afterEach(cleanup);

describe("Facade RichTextInput", () => {
  test("exposes the bounded Mantine toolbar with explicit and default labels", async () => {
    const { rerender } = render(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          value={{
            type: "doc",
            content: [
              {
                type: "paragraph",
                content: [{ type: "text", text: "Draft" }],
              },
            ],
          }}
          onChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    const textbox = screen.getByRole("textbox", { name: "Description" });
    expect(
      textbox.closest('[data-myoxus-ui-role="input:rich-text"]'),
    ).not.toBeNull();
    expect(screen.getByLabelText("Description")).toBe(textbox);
    for (const label of [
      labels.boldControlLabel,
      labels.italicControlLabel,
      labels.strikeControlLabel,
      labels.codeControlLabel,
      labels.linkControlLabel,
      labels.unlinkControlLabel,
      labels.undoControlLabel,
      labels.redoControlLabel,
    ]) {
      expect(await screen.findByRole("button", { name: label })).not.toBeNull();
    }
    expect(screen.queryByRole("button", { name: "Heading 1" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Bullet list" })).toBeNull();

    rerender(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          value={{ type: "doc", content: [{ type: "paragraph" }] }}
          onChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );
    expect(screen.getByRole("button", { name: "Bold" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "Add link" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "Undo" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "Redo" })).not.toBeNull();
  });

  test("preserves edited canonical content and mounted surface across transient busy lock, undo and redo", () => {
    const onChange = vi.fn();
    const { rerender } = render(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          value={{ type: "doc", content: [{ type: "paragraph" }] }}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    const surface = getEditableSurface();
    pasteClipboard(surface, { plain: "Edited" });
    fireEvent.keyDown(surface, { key: "a", ctrlKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Bold" }));
    fireEvent.keyDown(surface, { key: "End", ctrlKey: true });
    fireEvent.keyDown(surface, { key: "Enter", shiftKey: true });
    pasteClipboard(surface, { plain: "Next line" });

    const edited = {
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "Edited", marks: [{ type: "bold" }] },
            { type: "hardBreak" },
            { type: "text", text: "Next line" },
          ],
        },
      ],
    };
    expect(onChange).toHaveBeenLastCalledWith(edited);
    expect(document.querySelector("strong")?.textContent).toBe("Edited");
    expect(document.querySelector("br[data-rt-hard-break]")).not.toBeNull();
    expect(surface.textContent).toBe("EditedNext line");

    // Transient busy lock (e.g. while saving) keeps the exact same surface DOM node mounted.
    rerender(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          busy
          value={edited}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );
    expect(getEditableSurface()).toBe(surface);
    expect(surface.getAttribute("aria-busy")).toBe("true");

    rerender(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          busy={false}
          value={edited}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );
    expect(getEditableSurface()).toBe(surface);

    const undoButton = screen.getByRole("button", { name: "Undo" });
    const redoButton = screen.getByRole("button", { name: "Redo" });
    fireEvent.click(undoButton);
    fireEvent.click(undoButton);
    fireEvent.click(undoButton);
    fireEvent.click(undoButton);
    expect(onChange).toHaveBeenLastCalledWith({
      type: "doc",
      content: [{ type: "paragraph" }],
    });

    fireEvent.click(redoButton);
    fireEvent.click(redoButton);
    fireEvent.click(redoButton);
    fireEvent.click(redoButton);
    expect(onChange).toHaveBeenLastCalledWith(edited);
    expect(document.querySelector("strong")?.textContent).toBe("Edited");
    expect(surface.textContent).toBe("EditedNext line");
  });

  test("preserves focus across IME composition, supports Cmd+X cut and spellcheck replacement", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider env="test">
        <RichTextInput
          aria-label="Description"
          labels={labels}
          value={{
            type: "doc",
            content: [
              { type: "paragraph", content: [{ type: "text", text: "Caf" }] },
            ],
          }}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    const surface = getEditableSurface();
    surface.focus();
    expect(document.activeElement).toBe(surface);

    // Simulate dead-key / IME composition mutating the text node directly.
    fireEvent.compositionStart(surface);
    const p = surface.querySelector("p")!;
    p.textContent = "Café";
    fireEvent.compositionEnd(surface);

    // Surface must NOT remount or lose focus on IME commit.
    expect(getEditableSurface()).toBe(surface);
    expect(document.activeElement).toBe(surface);
    expect(onChange).toHaveBeenLastCalledWith({
      type: "doc",
      content: [
        { type: "paragraph", content: [{ type: "text", text: "Café" }] },
      ],
    });

    // Cmd+X / cut removes selected text and writes plain text to clipboardData.
    fireEvent.keyDown(surface, { key: "a", ctrlKey: true });
    const setData = vi.fn();
    fireEvent.cut(surface, { clipboardData: { setData } });
    expect(setData).toHaveBeenCalledWith("text/plain", "Café");
    expect(onChange).toHaveBeenLastCalledWith({
      type: "doc",
      content: [{ type: "paragraph" }],
    });
    expect(document.activeElement).toBe(surface);

    // Spellcheck `insertReplacementText` via beforeinput dataTransfer replaces target range.
    pasteClipboard(surface, { plain: "helo" });
    const textNode = surface.querySelector("p")?.firstChild?.firstChild;
    expect(textNode).not.toBeNull();
    const beforeInput = new InputEvent("beforeinput", {
      bubbles: true,
      cancelable: true,
      inputType: "insertReplacementText",
      data: null,
    });
    Object.defineProperty(beforeInput, "dataTransfer", {
      value: { getData: () => "hello" },
    });
    Object.defineProperty(beforeInput, "getTargetRanges", {
      value: () => [
        {
          startContainer: textNode!,
          startOffset: 0,
          endContainer: textNode!,
          endOffset: 4,
          collapsed: false,
        },
      ],
    });
    act(() => {
      surface.dispatchEvent(beforeInput);
    });
    expect(onChange).toHaveBeenLastCalledWith({
      type: "doc",
      content: [
        { type: "paragraph", content: [{ type: "text", text: "hello" }] },
      ],
    });
  });

  test("parses schema-filtered HTML paste and inherits active cursor marks on plain-text paste", () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider env="test">
        <RichTextInput
          aria-label="Description"
          labels={labels}
          value={{
            type: "doc",
            content: [
              {
                type: "paragraph",
                content: [
                  { type: "text", text: "Start ", marks: [{ type: "bold" }] },
                ],
              },
            ],
          }}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    const surface = getEditableSurface();
    // Plain-text paste inherits active cursor bold mark.
    pasteClipboard(surface, { plain: "bolded" });
    expect(onChange).toHaveBeenLastCalledWith({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "Start bolded", marks: [{ type: "bold" }] },
          ],
        },
      ],
    });

    // HTML paste allows bold/italic/strike/code/safe links and strips scripts & unsafe links.
    fireEvent.keyDown(surface, { key: "a", ctrlKey: true });
    pasteClipboard(surface, {
      html: '<p><strong>Strong</strong> <em>Em</em> <code>fn()</code> <a href="https://example.test/ok">Ok</a> <a href="javascript:alert(1)">Bad</a><script>evil()</script></p><ul><li>Item 2</li></ul>',
      plain: "fallback",
    });
    expect(onChange).toHaveBeenLastCalledWith({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "Strong", marks: [{ type: "bold" }] },
            { type: "text", text: " " },
            { type: "text", text: "Em", marks: [{ type: "italic" }] },
            { type: "text", text: " " },
            { type: "text", text: "fn()", marks: [{ type: "code" }] },
            { type: "text", text: " " },
            {
              type: "text",
              text: "Ok",
              marks: [
                { type: "link", attrs: { href: "https://example.test/ok" } },
              ],
            },
            { type: "text", text: " Bad" },
          ],
        },
        {
          type: "paragraph",
          content: [{ type: "text", text: "Item 2" }],
        },
      ],
    });
  });

  test("deletes emoji graphemes, words, and lines without splitting surrogate pairs", () => {
    const emojiDoc = canonicalRichTextDocument({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [{ type: "text", text: "Hi 😀" }],
        },
      ],
    });
    // Backspace after surrogate-pair emoji deletes the whole emoji atomically.
    const afterEmojiBackspace = deleteSelection(
      emojiDoc,
      { anchor: 5, focus: 5 },
      "backward",
      "character",
    );
    expect(afterEmojiBackspace.doc).toEqual({
      type: "doc",
      content: [
        { type: "paragraph", content: [{ type: "text", text: "Hi " }] },
      ],
    });

    // Word backward deletion removes the whole trailing word.
    const sentenceDoc = canonicalRichTextDocument({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [{ type: "text", text: "alpha beta gamma" }],
        },
      ],
    });
    const afterWordBack = deleteSelection(
      sentenceDoc,
      { anchor: 16, focus: 16 },
      "backward",
      "word",
    );
    expect(afterWordBack.doc).toEqual({
      type: "doc",
      content: [
        { type: "paragraph", content: [{ type: "text", text: "alpha beta " }] },
      ],
    });

    // Line backward deletion clears up to the preceding hardBreak.
    const twoLineDoc = canonicalRichTextDocument({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "line one" },
            { type: "hardBreak" },
            { type: "text", text: "line two" },
          ],
        },
      ],
    });
    const afterLineBack = deleteSelection(
      twoLineDoc,
      { anchor: 17, focus: 17 },
      "backward",
      "line",
    );
    expect(afterLineBack.doc).toEqual({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [{ type: "text", text: "line one" }, { type: "hardBreak" }],
        },
      ],
    });
  });

  test("supports Link popover auto-focus, Escape isolation, empty-URL unlink, partial/multi-link Unlink, and openOnClick: false", async () => {
    const onChange = vi.fn();
    const onParentKeyDown = vi.fn();
    render(
      <MyoxusUIProvider env="test">
        <div onKeyDown={onParentKeyDown}>
          <RichTextInput
            aria-label="Description"
            labels={labels}
            value={{
              type: "doc",
              content: [
                {
                  type: "paragraph",
                  content: [
                    { type: "text", text: "Plain " },
                    {
                      type: "text",
                      text: "One",
                      marks: [
                        {
                          type: "link",
                          attrs: { href: "https://example.test/1" },
                        },
                      ],
                    },
                    { type: "text", text: " " },
                    {
                      type: "text",
                      text: "Two",
                      marks: [
                        {
                          type: "link",
                          attrs: { href: "https://example.test/2" },
                        },
                      ],
                    },
                  ],
                },
              ],
            }}
            onChange={onChange}
          />
        </div>
      </MyoxusUIProvider>,
    );

    const surface = getEditableSurface();

    // openOnClick: false prevents navigation on ordinary clicks in edit mode.
    const firstAnchor = surface.querySelector("a")!;
    const clickEvent = new MouseEvent("click", {
      bubbles: true,
      cancelable: true,
    });
    firstAnchor.dispatchEvent(clickEvent);
    expect(clickEvent.defaultPrevented).toBe(true);

    // Selecting across plain text + two distinct links enables Unlink!
    fireEvent.keyDown(surface, { key: "a", ctrlKey: true });
    const unlinkBtn = screen.getByRole<HTMLButtonElement>("button", {
      name: "Remove link",
    });
    expect(unlinkBtn.disabled).toBe(false);

    // Open Link popover -> URL input receives focus, Escape closes ONLY popover (not parent!).
    onParentKeyDown.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Add link" }));
    const urlInput = await screen.findByLabelText("Link URL");
    await waitFor(() => expect(document.activeElement).toBe(urlInput));
    fireEvent.keyDown(urlInput, { key: "Escape" });
    await waitFor(() => expect(screen.queryByLabelText("Link URL")).toBeNull());
    expect(onParentKeyDown).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(surface);

    // Submitting an empty URL in the Link popover removes all links in selection cleanly.
    fireEvent.click(screen.getByRole("button", { name: "Add link" }));
    const urlInput2 = await screen.findByLabelText("Link URL");
    fireEvent.change(urlInput2, { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(surface.querySelector("a")).toBeNull());
  });

  test("coalesces typing bursts in undo stack and resets history on external value reload", () => {
    const onChange = vi.fn();
    const { rerender } = render(
      <MyoxusUIProvider env="test">
        <RichTextInput
          aria-label="Description"
          labels={labels}
          value={{ type: "doc", content: [{ type: "paragraph" }] }}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    const surface = getEditableSurface();
    act(() => {
      for (const ch of "Hello") {
        surface.dispatchEvent(
          new InputEvent("beforeinput", {
            bubbles: true,
            cancelable: true,
            inputType: "insertText",
            data: ch,
          }),
        );
      }
    });
    expect(surface.textContent).toBe("Hello");

    // One single Undo reverts the entire coalesced typing burst!
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(surface.textContent).toBe("");
    fireEvent.click(screen.getByRole("button", { name: "Redo" }));
    expect(surface.textContent).toBe("Hello");

    // External value reload clears stale undo/redo stacks.
    rerender(
      <MyoxusUIProvider env="test">
        <RichTextInput
          aria-label="Description"
          labels={labels}
          value={{
            type: "doc",
            content: [
              {
                type: "paragraph",
                content: [{ type: "text", text: "Reloaded from server" }],
              },
            ],
          }}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByRole<HTMLButtonElement>("button", { name: "Undo" }).disabled,
    ).toBe(true);
    expect(
      screen.getByRole<HTMLButtonElement>("button", { name: "Redo" }).disabled,
    ).toBe(true);
  });

  test("lets Mod+Enter and Escape bubble to owning cell editors when link popover is closed", () => {
    const onParentKeyDown = vi.fn();
    render(
      <MyoxusUIProvider>
        <div onKeyDown={onParentKeyDown}>
          <RichTextInput
            aria-label="Description"
            labels={labels}
            value={{
              type: "doc",
              content: [
                {
                  type: "paragraph",
                  content: [{ type: "text", text: "Draft" }],
                },
              ],
            }}
            onChange={vi.fn()}
          />
        </div>
      </MyoxusUIProvider>,
    );

    const surface = getEditableSurface();
    fireEvent.keyDown(surface, { key: "Enter", ctrlKey: true });
    fireEvent.keyDown(surface, { key: "Escape" });

    expect(onParentKeyDown).toHaveBeenCalledTimes(2);
    expect(onParentKeyDown.mock.calls[0]?.[0].defaultPrevented).toBe(false);
    expect(onParentKeyDown.mock.calls[1]?.[0].defaultPrevented).toBe(false);
  });

  test("removes mutation controls and contentEditable when read-only or unstyled", async () => {
    const { rerender } = render(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          readOnly
          value={{ type: "doc", content: [{ type: "paragraph" }] }}
          onChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    const container = await waitFor(() => screen.getByLabelText("Description"));
    expect(container.getAttribute("data-myoxus-ui-role")).toBe(
      "input:rich-text",
    );
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(screen.queryByRole("button", { name: "Bold" })).toBeNull();
    expect(document.querySelector("[contenteditable]")).toBeNull();

    rerender(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          readOnly
          unstyled
          value={{
            type: "doc",
            content: [
              {
                type: "paragraph",
                content: [{ type: "text", text: "Unstyled preview" }],
              },
            ],
          }}
          onChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );
    const unstyledContainer = screen.getByLabelText("Description");
    expect(unstyledContainer.getAttribute("data-myoxus-ui-role")).toBe(
      "input:rich-text",
    );
    expect(unstyledContainer.textContent).toBe("Unstyled preview");
  });

  test("renders every canonical mark and synchronizes a server value change", async () => {
    const { rerender } = render(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          readOnly
          value={{
            type: "doc",
            content: [
              {
                type: "paragraph",
                content: [
                  { type: "text", text: "Bold", marks: [{ type: "bold" }] },
                  {
                    type: "text",
                    text: " italic",
                    marks: [{ type: "italic" }],
                  },
                  {
                    type: "text",
                    text: " strike",
                    marks: [{ type: "strike" }],
                  },
                  { type: "text", text: " code", marks: [{ type: "code" }] },
                  { type: "hardBreak" },
                  {
                    type: "text",
                    text: "link",
                    marks: [
                      {
                        type: "link",
                        attrs: { href: "https://example.test/spec" },
                      },
                    ],
                  },
                ],
              },
            ],
          }}
          onChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    await waitFor(() =>
      expect(document.querySelector("strong")).not.toBeNull(),
    );
    expect(document.querySelector("em")?.textContent).toBe(" italic");
    expect(document.querySelector("s")?.textContent).toBe(" strike");
    expect(document.querySelector("code")?.textContent).toBe(" code");
    expect(document.querySelector("br")).not.toBeNull();
    expect(document.querySelector("a")?.getAttribute("href")).toBe(
      "https://example.test/spec",
    );

    rerender(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          readOnly
          value={{
            type: "doc",
            content: [
              {
                type: "paragraph",
                content: [{ type: "text", text: "Remote canonical value" }],
              },
            ],
          }}
          onChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );
    await waitFor(() =>
      expect(screen.getByLabelText("Description").textContent).toBe(
        "Remote canonical value",
      ),
    );
  });

  test("keeps hostile attributes inert, deduplicates marks, and prevents prototype pollution", async () => {
    const hostileAttributes = JSON.parse(
      '{"href":"https://example.test/safe","target":"_self","class":"injected","__proto__":{"polluted":true}}',
    ) as Record<string, unknown>;

    const canonical = canonicalRichTextDocument({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "" },
            {
              type: "text",
              text: "Safe link",
              marks: [
                { type: "bold" },
                { type: "bold" },
                { type: "link", attrs: hostileAttributes },
                { type: "unknown" },
              ],
            },
          ],
        },
      ],
    });

    expect(canonical).toEqual({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            {
              type: "text",
              text: "Safe link",
              marks: [
                { type: "bold" },
                { type: "link", attrs: { href: "https://example.test/safe" } },
              ],
            },
          ],
        },
      ],
    });
    expect(normalizeRichTextLinkHref("mailto:team@example.test")).toBe(
      "mailto:team@example.test",
    );
    expect(normalizeRichTextLinkHref("mailto:")).toBeNull();
    expect(normalizeRichTextLinkHref("javascript:alert(1)")).toBeNull();
    expect(normalizeRichTextLinkHref("/relative/path")).toBeNull();
    expect(
      (Object.prototype as { polluted?: boolean }).polluted,
    ).toBeUndefined();

    render(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          readOnly
          value={{
            type: "doc",
            content: [
              {
                type: "paragraph",
                content: [
                  {
                    type: "text",
                    text: "Safe link",
                    marks: [{ type: "link", attrs: hostileAttributes }],
                  },
                ],
              },
            ],
          }}
          onChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    const link = await waitFor(() => {
      const rendered = document.querySelector("a");
      expect(rendered).not.toBeNull();
      return rendered;
    });
    expect(link?.getAttribute("href")).toBe("https://example.test/safe");
    expect(link?.getAttribute("target")).toBe("_blank");
    expect(link?.getAttribute("class")).toBeNull();
    expect(
      (Object.prototype as { polluted?: boolean }).polluted,
    ).toBeUndefined();
  });
});
