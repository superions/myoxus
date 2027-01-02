// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { notify } from "@myoxus/ui-facade";
import { afterEach, describe, expect, test, vi } from "vitest";

import { notifyImportResult } from "./import";

const t = {
  language: "en",
  "com.myoxus.conversion.best-effort": () =>
    "Unsupported document content may be omitted.",
  "com.myoxus.conversion.limited": () => "Imported with limitations",
  "com.myoxus.email.preview.remote-images-blocked": () =>
    "External images were blocked for privacy.",
  "com.myoxus.import.email.attachments-skipped": ({
    count,
  }: {
    count: string;
  }) => `Skipped attachments: ${count}`,
  "com.myoxus.import.markdown.reference-diagnostics.title": () =>
    "Diagnostic title",
  "com.myoxus.import.markdown.reference-diagnostics.message": (options: {
    unresolved: string;
    unsupported: string;
  }) => `${options.unresolved} unresolved, ${options.unsupported} unsupported`,
  "com.myoxus.import.status.success.title": () => "Import completed",
  "com.myoxus.import.status.success.message": () => "Import succeeded",
  "com.myoxus.markdown.table-diagnostics": ({ count }: { count: string }) =>
    `${count} tables retained as HTML source`,
} as never;

afterEach(() => vi.restoreAllMocks());

describe("document import result notification", () => {
  test("does not duplicate the owned Word result with generic success", () => {
    const success = vi
      .spyOn(notify, "success")
      .mockImplementation(() => "success");
    const warning = vi
      .spyOn(notify, "warning")
      .mockImplementation(() => "warning");
    notifyImportResult(t, {
      docIds: ["created"],
      docx: {
        attemptId: "attempt",
        status: "complete",
        id: "created",
        title: "Word title",
        workspaceId: "origin",
        workspaceName: "Origin",
        origin: "/origin",
        ready: true,
        warnings: [{ code: "missing_image_omitted", count: 1 }],
      },
    });
    expect(success).not.toHaveBeenCalled();
    expect(warning).not.toHaveBeenCalled();
  });

  test("keeps single-channel ownership for unlocked multi-format Office imports", () => {
    const success = vi
      .spyOn(notify, "success")
      .mockImplementation(() => "success");
    notifyImportResult(t, {
      docIds: ["unlocked-odt"],
      docx: {
        attemptId: "attempt-odt",
        status: "complete",
        id: "unlocked-odt",
        title: "Unlocked ODT",
        filename: "locked.odt",
        workspaceId: "origin",
        workspaceName: "Origin",
        origin: "/origin",
        ready: true,
        warnings: [],
      },
    });
    expect(success).not.toHaveBeenCalled();
  });
  test("does not duplicate the owned PowerPoint result with generic success", () => {
    const success = vi
      .spyOn(notify, "success")
      .mockImplementation(() => "success");
    const warning = vi
      .spyOn(notify, "warning")
      .mockImplementation(() => "warning");
    notifyImportResult(t, {
      docIds: ["created-deck"],
      pptx: {
        attemptId: "attempt-pptx",
        status: "complete",
        id: "created-deck",
        title: "Deck title",
        filename: "deck.pptx",
        workspaceId: "origin",
        workspaceName: "Origin",
        origin: "/origin",
        ready: true,
        bestEffort: true,
        slideCount: 4,
        warnings: [{ code: "shape_rasterized", count: 1 }],
      },
    });
    expect(success).not.toHaveBeenCalled();
    expect(warning).not.toHaveBeenCalled();
  });

  test("warns with the aggregate Markdown diagnostic counts", () => {
    const warning = vi
      .spyOn(notify, "warning")
      .mockImplementation(() => "warning");
    const success = vi
      .spyOn(notify, "success")
      .mockImplementation(() => "success");

    notifyImportResult(t, {
      docIds: ["source"],
      markdownDiagnostics: {
        unresolvedReferences: 2,
        unsupportedReferences: 1,
      },
    });

    expect(warning).toHaveBeenCalledWith({
      title: "Diagnostic title",
      message: "2 unresolved, 1 unsupported",
    });
    expect(success).not.toHaveBeenCalled();
  });

  test("surfaces skipped attachments and blocked remote images for e-mail imports", () => {
    const warning = vi
      .spyOn(notify, "warning")
      .mockImplementation(() => "warning");
    const success = vi
      .spyOn(notify, "success")
      .mockImplementation(() => "success");

    notifyImportResult(t, {
      docIds: ["email-1"],
      email: {
        status: "complete",
        workspaceId: "ws-1",
        id: "email-1",
        title: "Budget Update",
        filename: "budget.eml",
        warnings: [{ code: "attachment_blocked_by_mime_policy", count: 1 }],
        attachmentsImported: 1,
        attachmentsSkipped: 1,
        skippedAttachments: [
          {
            filename: "macro.exe",
            mime: "application/x-msdownload",
            reason: "blocked",
          },
        ],
        remoteImagesBlocked: true,
        remoteImagesBlockedCount: 1,
        ready: true,
      },
    });

    expect(warning).toHaveBeenCalledWith({
      title: "Imported with limitations",
      message:
        "Skipped attachments: 1 External images were blocked for privacy.",
    });
    expect(success).not.toHaveBeenCalled();
  });
});
