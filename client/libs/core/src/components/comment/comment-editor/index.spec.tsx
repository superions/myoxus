// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import type { CommentAttachment } from "@myoxus/core/modules/comment/types";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { Store } from "@virgultum/editor/store";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { CommentEditor } from "./index";

vi.mock("@myoxus/i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/i18n")>();
  const { default: en } =
    await import("../../../../../i18n/src/resources/en.json");
  return {
    ...actual,
    useI18n: () =>
      new Proxy(
        {},
        {
          get: (_target, key: string) =>
            key === "language"
              ? "en"
              : (options: Record<string, string> = {}) =>
                  Object.entries(options).reduce(
                    (text, [name, value]) =>
                      text.replaceAll(`{{${name}}}`, value),
                    (en as Record<string, string>)[key] ?? key,
                  ),
        },
      ),
  };
});

vi.mock("@myoxus/core/modules/comment/services/snapshot-helper", () => ({
  SnapshotHelper: class {},
}));
vi.mock("@myoxus/core/modules/peek-view", () => ({
  PeekViewService: class {},
}));
const snapshotHelperMock = {
  isDocEmpty: vi.fn(() => true),
  getSnapshot: vi.fn(),
  createStore: vi.fn(),
};
const peekViewOpenMock = vi.fn();
const mockServiceBundle = {
  ...snapshotHelperMock,
  peekView: { open: peekViewOpenMock },
};

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  return {
    ...actual,
    useFramework: () => ({}),
    useService: () => mockServiceBundle,
    useServiceOptional: () => undefined,
  };
});
vi.mock("@virgultum/editor/store", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@virgultum/editor/store")>();
  let id = 0;
  return {
    ...actual,
    Store: class {
      id = "comment-draft";
      slots = {
        blockUpdated: { subscribe: () => ({ unsubscribe() {} }) },
        rootAdded: { subscribe: () => ({ unsubscribe() {} }) },
      };
    },
    nanoid: () => `attachment-${++id}`,
  };
});
vi.mock("@virgultum/editor/shared/utils", () => ({
  isValidUrl: (value: string) => /^https?:\/\//.test(value),
  openFilesWith: vi.fn(),
}));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("comment attachment preview lifecycle", () => {
  test("keeps pending previews alive across dropzone uploads, replaces them with remote URLs, and uses zero editor-host elements", async () => {
    const revoke = vi
      .spyOn(URL, "revokeObjectURL")
      .mockImplementation(() => {});
    vi.spyOn(URL, "createObjectURL")
      .mockReturnValueOnce("blob:first")
      .mockReturnValueOnce("blob:second");
    const first = Promise.withResolvers<string>();
    const second = Promise.withResolvers<string>();
    const upload = vi
      .fn()
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const doc = new Store({} as never);

    function Draft() {
      const [attachments, setAttachments] = useState<CommentAttachment[]>([]);
      return (
        <CommentEditor
          doc={doc}
          attachments={attachments}
          onAttachmentsChange={setAttachments}
          uploadCommentAttachment={upload}
        />
      );
    }

    const view = render(
      <MyoxusUIProvider>
        <Draft />
      </MyoxusUIProvider>,
    );

    expect(view.container.querySelectorAll("editor-host")).toHaveLength(0);
    expect(
      view.container.querySelector('[data-page-renderer="comment"]'),
    ).toBeTruthy();

    const dropzoneRoot = view.container.querySelector(
      ".mantine-Dropzone-root",
    )!;
    const files = [
      new File(["one"], "one.png", { type: "image/png" }),
      new File(["two"], "two.png", { type: "image/png" }),
    ];

    await act(async () => {
      fireEvent.drop(dropzoneRoot, {
        dataTransfer: {
          files,
          items: files.map((file) => ({
            kind: "file",
            type: file.type,
            getAsFile: () => file,
          })),
          types: ["Files"],
        },
      });
    });

    await waitFor(() => {
      expect(
        screen.getByRole("img", { name: "one.png" }).getAttribute("src"),
      ).toBe("blob:first");
    });
    expect(
      screen.getByRole("img", { name: "two.png" }).getAttribute("src"),
    ).toBe("blob:second");
    expect(screen.getByRole("button", { name: "Remove one.png" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Add attachment" })).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "Submit comment" }),
    ).toHaveProperty("disabled", true);
    expect(revoke).not.toHaveBeenCalled();

    await act(async () => first.resolve("https://server.test/one.png"));
    await waitFor(() =>
      expect(
        screen.getByRole("img", { name: "one.png" }).getAttribute("src"),
      ).toBe("https://server.test/one.png"),
    );
    expect(
      screen.getByRole("img", { name: "two.png" }).getAttribute("src"),
    ).toBe("blob:second");
    expect(revoke.mock.calls).toEqual([["blob:first"]]);
    expect(
      screen.getByRole("button", { name: "Submit comment" }),
    ).toHaveProperty("disabled", true);

    await act(async () => second.resolve("https://server.test/two.png"));
    await waitFor(() =>
      expect(
        screen.getByRole("img", { name: "two.png" }).getAttribute("src"),
      ).toBe("https://server.test/two.png"),
    );
    expect(
      screen.getByRole("button", { name: "Submit comment" }),
    ).toHaveProperty("disabled", false);
    expect(revoke.mock.calls).toEqual([["blob:first"], ["blob:second"]]);

    view.unmount();
    expect(revoke).toHaveBeenCalledTimes(2);
  });

  test("handles clipboard image paste uploads cleanly", async () => {
    vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:pasted");
    const revoke = vi
      .spyOn(URL, "revokeObjectURL")
      .mockImplementation(() => {});
    const upload = vi.fn().mockResolvedValue("https://server.test/pasted.png");
    const doc = new Store({} as never);

    function Draft() {
      const [attachments, setAttachments] = useState<CommentAttachment[]>([]);
      return (
        <CommentEditor
          doc={doc}
          attachments={attachments}
          onAttachmentsChange={setAttachments}
          uploadCommentAttachment={upload}
        />
      );
    }

    const view = render(
      <MyoxusUIProvider>
        <Draft />
      </MyoxusUIProvider>,
    );

    const editor = view.container.querySelector('[data-readonly="false"]')!;
    const pastedFile = new File(["img"], "pasted.png", { type: "image/png" });
    await act(async () => {
      fireEvent.paste(editor, {
        clipboardData: { files: [pastedFile] },
      });
    });

    await waitFor(() =>
      expect(
        screen.getByRole("img", { name: "pasted.png" }).getAttribute("src"),
      ).toBe("https://server.test/pasted.png"),
    );
    expect(revoke).toHaveBeenCalledWith("blob:pasted");
  });

  test("scopes bare Enter submit to [data-page-body] so toolbar buttons never submit the comment", () => {
    snapshotHelperMock.isDocEmpty.mockReturnValue(false);
    const onCommit = vi.fn();
    const doc = new Store({} as never);

    render(
      <MyoxusUIProvider>
        <CommentEditor doc={doc} onCommit={onCommit} />
      </MyoxusUIProvider>,
    );

    const boldButton = screen.getByRole("button", { name: "Bold" });
    fireEvent.keyDown(boldButton, { key: "Enter" });
    expect(onCommit).not.toHaveBeenCalled();

    const body = document.querySelector("[data-page-body]")!;
    fireEvent.keyDown(body, { key: "Enter" });
    expect(onCommit).toHaveBeenCalledOnce();
    snapshotHelperMock.isDocEmpty.mockReturnValue(true);
  });

  test("closing the inline Link popover with Escape does not discard the outer comment draft", async () => {
    const onCancel = vi.fn();
    const doc = new Store({} as never);

    render(
      <MyoxusUIProvider>
        <CommentEditor doc={doc} onCancel={onCancel} />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Link" }));
    const dialog = await screen.findByRole("dialog");
    const urlInput = dialog.querySelector("input") ?? dialog;

    fireEvent.keyDown(urlInput, { key: "Escape" });

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(onCancel).not.toHaveBeenCalled();
  });

  test("sets store.readonly when hydrating a readonly defaultSnapshot and isolates attachment clicks", async () => {
    const hydratedStore = Object.assign(new Store({} as never), {
      readonly: false,
    });
    const snapshot = { type: "page", meta: {}, blocks: {} } as never;
    snapshotHelperMock.createStore.mockResolvedValue(hydratedStore);
    const parentClick = vi.fn();

    render(
      <MyoxusUIProvider>
        <div onClick={parentClick}>
          <CommentEditor
            readonly
            defaultSnapshot={snapshot}
            attachments={[
              {
                id: "att-1",
                filename: "photo.png",
                mimeType: "image/png",
                url: "https://server.test/photo.png",
              },
            ]}
          />
        </div>
      </MyoxusUIProvider>,
    );

    await waitFor(() => {
      expect(hydratedStore.readonly).toBe(true);
    });

    const tile = screen.getByRole("button", { name: "photo.png" });
    fireEvent.click(tile);
    expect(parentClick).not.toHaveBeenCalled();
    expect(peekViewOpenMock).toHaveBeenCalledOnce();
  });
});
