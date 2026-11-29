// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
/** @vitest-environment happy-dom */

import {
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
    '[data-myoxus-ui-role="input:rich-text"] [contenteditable="true"]',
  );
  if (!surface) {
    throw new Error("RichTextInput editable surface is not mounted");
  }
  return surface;
}

function pastePlainText(target: HTMLElement, text: string) {
  fireEvent.paste(target, {
    clipboardData: {
      files: [],
      getData: (type: string) => (type === "text/plain" ? text : ""),
      items: [],
      types: ["text/plain"],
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

    // Consumers such as TaskRecurrence omit `labels` and rely on built-in defaults.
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

  test("preserves edited canonical content through toolbar marks, hard break, undo and redo", () => {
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
    pastePlainText(surface, "Edited");
    fireEvent.keyDown(surface, { key: "a", ctrlKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Bold" }));
    fireEvent.keyDown(surface, { key: "End", ctrlKey: true });
    fireEvent.keyDown(surface, { key: "Enter", shiftKey: true });
    pastePlainText(surface, "Next line");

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
    expect(getEditableSurface().textContent).toBe("EditedNext line");

    // Transient readOnly flip (e.g. while saving) must preserve undo/redo history.
    rerender(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          readOnly
          value={edited}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );
    rerender(
      <MyoxusUIProvider>
        <RichTextInput
          aria-label="Description"
          labels={labels}
          readOnly={false}
          value={edited}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    // Undo pasted text, hardBreak, bold mark, and initial paste back to empty doc.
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
    expect(getEditableSurface().textContent).toBe("EditedNext line");
  });

  test("supports italic, strike, inline code, Mod-A+Backspace, and link popover protocol checks", async () => {
    const onChange = vi.fn();
    render(
      <MyoxusUIProvider env="test">
        <RichTextInput
          aria-label="Description"
          labels={labels}
          value={{
            type: "doc",
            content: [
              { type: "paragraph", content: [{ type: "text", text: "Hello" }] },
            ],
          }}
          onChange={onChange}
        />
      </MyoxusUIProvider>,
    );

    const surface = getEditableSurface();
    fireEvent.keyDown(surface, { key: "a", ctrlKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Italic" }));
    fireEvent.click(screen.getByRole("button", { name: "Strikethrough" }));
    fireEvent.click(screen.getByRole("button", { name: "Inline code" }));

    expect(document.querySelector("em")?.textContent).toBe("Hello");
    expect(document.querySelector("s")?.textContent).toBe("Hello");
    expect(document.querySelector("code")?.textContent).toBe("Hello");

    // Open link popover and verify disallowed protocols are rejected without mutating doc.
    const callCountBeforeInvalid = onChange.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Add link" }));
    const urlInput = await screen.findByLabelText("Link URL");
    fireEvent.change(urlInput, { target: { value: "javascript:alert(1)" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(onChange).toHaveBeenCalledTimes(callCountBeforeInvalid);
    expect(document.querySelector("a")).toBeNull();

    // Valid https link applies cleanly and Unlink removes it.
    fireEvent.change(urlInput, {
      target: { value: "https://example.test/docs" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(document.querySelector("a")?.getAttribute("href")).toBe(
        "https://example.test/docs",
      ),
    );
    expect(document.querySelector("a")?.getAttribute("target")).toBe("_blank");
    expect(document.querySelector("a")?.getAttribute("class")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Remove link" }));
    expect(document.querySelector("a")).toBeNull();

    // Mod-A + Backspace produces exact canonical empty document (no empty content/marks/text).
    fireEvent.keyDown(surface, { key: "a", ctrlKey: true });
    fireEvent.keyDown(surface, { key: "Backspace" });
    expect(onChange).toHaveBeenLastCalledWith({
      type: "doc",
      content: [{ type: "paragraph" }],
    });
  });

  test("lets Mod+Enter and Escape bubble to owning cell editors", () => {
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
