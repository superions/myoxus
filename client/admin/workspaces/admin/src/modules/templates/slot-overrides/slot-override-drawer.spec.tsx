// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/** @vitest-environment happy-dom */
import { TemplateSlotScope, TemplateSlotStatus } from "@myoxus/graphql";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const slotContentMock = vi.hoisted(() => ({
  value: {
    content: {
      scope: "MAIL",
      slotPath: "de/verify-email.html",
      systemContent: "<p>System default</p>",
      effectiveContent: "<p>System default</p>",
      overrideContent: null as string | null,
      status: "SYSTEM",
      incompatibilityReason: null as string | null,
      updatedBy: null as string | null,
      updatedAt: null as string | null,
    },
    isLoading: false,
    error: undefined as Error | undefined,
    mutate: vi.fn().mockResolvedValue(undefined),
  },
}));

const upsertTriggerMock = vi.hoisted(() => vi.fn());
const resetTriggerMock = vi.hoisted(() => vi.fn());

vi.mock("@myoxus/i18n", () => ({
  useI18n: () => ({
    language: "en",
    t: (key: string) => key,
    "com.myoxus.peek-view-controls.close": () => "Close",
  }),
}));

vi.mock("./api", () => ({
  useTemplateSlotContentQuery: () => slotContentMock.value,
  useUpsertTemplateSlotOverrideMutation: () => ({
    trigger: upsertTriggerMock,
  }),
  useResetTemplateSlotOverrideMutation: () => ({
    trigger: resetTriggerMock,
  }),
  downloadSlotContentFile: vi.fn(),
}));

import { buildSandboxedPreviewSrcDoc } from "./slot-metadata";
import { SlotOverrideDrawer } from "./slot-override-drawer";

const SAMPLE_SLOT = {
  scope: TemplateSlotScope.MAIL,
  slotPath: "de/verify-email.html",
  group: "template",
  locale: "de",
  status: TemplateSlotStatus.SYSTEM,
  systemSha256: "abc",
  overrideSha256: null,
  incompatibilityReason: null,
  updatedBy: null,
  updatedAt: null,
};

const SECOND_SLOT = {
  ...SAMPLE_SLOT,
  slotPath: "de/welcome.html",
};

describe("SlotOverrideDrawer security and UX invariants", () => {
  beforeEach(() => {
    slotContentMock.value = {
      content: {
        scope: TemplateSlotScope.MAIL,
        slotPath: "de/verify-email.html",
        systemContent: "<p>System default</p>",
        effectiveContent: "<p>System default</p>",
        overrideContent: null,
        status: TemplateSlotStatus.SYSTEM,
        incompatibilityReason: null,
        updatedBy: null,
        updatedAt: null,
      },
      isLoading: false,
      error: undefined,
      mutate: vi.fn().mockResolvedValue(undefined),
    };
    upsertTriggerMock.mockReset();
    resetTriggerMock.mockReset();
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  test("renders strictly passive sandboxed preview iframe (sandbox=''), disables Save on preview error, and re-enables Save on edit", async () => {
    const onPreview = vi
      .fn()
      .mockResolvedValueOnce({
        valid: true,
        error: null,
        subject: "Verify your email",
        html: "<!doctype html><html><body><p>Preview</p></body></html>",
        text: "Preview",
      })
      .mockResolvedValueOnce({
        valid: false,
        error: "Tera parse error at line 3",
        subject: null,
        html: null,
        text: null,
      });

    render(
      <MyoxusUIProvider>
        <SlotOverrideDrawer
          scope={TemplateSlotScope.MAIL}
          slot={SAMPLE_SLOT}
          onClose={vi.fn()}
          onMutated={vi.fn()}
          onPreview={onPreview}
          onSendTest={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    const editor = screen.getByTestId(
      "slot-override-editor",
    ) as HTMLTextAreaElement;
    fireEvent.change(editor, { target: { value: "<p>Edited draft</p>" } });
    const saveBtn = screen.getByTestId(
      "slot-override-save-button",
    ) as HTMLButtonElement;
    expect(saveBtn.disabled).toBe(false);

    fireEvent.click(screen.getByTestId("slot-drawer-tab-preview"));
    const frame = await screen.findByTestId("slot-override-preview-frame");
    expect(frame.tagName).toBe("IFRAME");
    expect(frame.getAttribute("sandbox")).toBe("");
    expect(frame.getAttribute("srcdoc")).toContain("<p>Preview</p>");

    fireEvent.click(screen.getByTestId("slot-override-refresh-preview"));
    const errAlert = await screen.findByTestId("slot-override-preview-error");
    expect(errAlert.textContent).toContain("Tera parse error at line 3");
    expect(saveBtn.disabled).toBe(true);

    // Editing the draft clears stale preview error and re-enables Save.
    fireEvent.click(screen.getByTestId("slot-drawer-tab-edit"));
    fireEvent.change(editor, { target: { value: "<p>Fixed draft</p>" } });
    expect(saveBtn.disabled).toBe(false);
  });

  test("prompts before discarding unsaved edits on drawer close and direct slot switch", async () => {
    const onClose = vi.fn();

    const { rerender } = render(
      <MyoxusUIProvider>
        <SlotOverrideDrawer
          scope={TemplateSlotScope.MAIL}
          slot={SAMPLE_SLOT}
          onClose={onClose}
          onMutated={vi.fn()}
          onPreview={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    const editor = screen.getByTestId(
      "slot-override-editor",
    ) as HTMLTextAreaElement;
    fireEvent.change(editor, { target: { value: "<p>Custom edit</p>" } });
    expect(screen.queryByTestId("slot-override-unsaved-badge")).not.toBeNull();

    // Direct slot A -> slot B switch while dirty opens confirmation instead of silently dropping edits.
    rerender(
      <MyoxusUIProvider>
        <SlotOverrideDrawer
          scope={TemplateSlotScope.MAIL}
          slot={SECOND_SLOT}
          onClose={onClose}
          onMutated={vi.fn()}
          onPreview={vi.fn()}
        />
      </MyoxusUIProvider>,
    );
    expect(
      await screen.findByTestId("admin-confirm-modal-confirm"),
    ).not.toBeNull();
    fireEvent.click(screen.getByTestId("admin-confirm-modal-cancel"));

    // Closing while dirty also prompts before calling onClose.
    fireEvent.click(screen.getByTestId("slot-override-cancel-button"));
    expect(onClose).not.toHaveBeenCalled();

    const confirmBtn = await screen.findByTestId("admin-confirm-modal-confirm");
    fireEvent.click(confirmBtn);
    await waitFor(() => {
      expect(onClose).toHaveBeenCalledTimes(1);
    });
  });

  test("validates broken incompatible override content explicitly instead of falling back to system default", async () => {
    slotContentMock.value.content = {
      ...slotContentMock.value.content,
      overrideContent: "{% if broken",
      status: TemplateSlotStatus.INCOMPATIBLE,
      incompatibilityReason: "Unexpected EOF",
    };
    const onPreview = vi.fn().mockResolvedValue({
      valid: false,
      error: "Unexpected EOF",
      subject: null,
      html: null,
      text: null,
    });

    render(
      <MyoxusUIProvider>
        <SlotOverrideDrawer
          scope={TemplateSlotScope.MAIL}
          slot={{
            ...SAMPLE_SLOT,
            status: TemplateSlotStatus.INCOMPATIBLE,
            incompatibilityReason: "Unexpected EOF",
          }}
          onClose={vi.fn()}
          onMutated={vi.fn()}
          onPreview={onPreview}
        />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByTestId("slot-drawer-tab-preview"));
    await screen.findByTestId("slot-override-preview-error");
    expect(onPreview).toHaveBeenCalledWith(
      "de/verify-email.html",
      "{% if broken",
      "de",
    );
  });

  test("wraps SVG previews into a self-contained HTML srcDoc for sandboxed iframe rendering", () => {
    const wrapped = buildSandboxedPreviewSrcDoc(
      "<svg><text>Card</text></svg>",
      "image/svg+xml",
    );
    expect(wrapped).toContain("<!doctype html>");
    expect(wrapped).toContain("<svg><text>Card</text></svg>");

    const plainHtml = buildSandboxedPreviewSrcDoc(
      "<p>Hello</p>",
      "text/html; charset=utf-8",
    );
    expect(plainHtml).toBe("<p>Hello</p>");
  });
});
