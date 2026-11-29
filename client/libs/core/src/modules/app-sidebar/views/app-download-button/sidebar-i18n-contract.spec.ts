// SPDX-License-Identifier: AGPL-3.0-or-later

import { readFileSync } from "node:fs";

import { describe, expect, test } from "vitest";

describe("sidebar i18n contract", () => {
  test("keeps visible sidebar status and download labels behind i18n keys", () => {
    const workspaceCard = readFileSync(
      new URL(
        "../../../../components/workspace-selector/workspace-directory.tsx",
        import.meta.url,
      ),
      "utf8",
    );
    const downloadButton = readFileSync(
      new URL("../desktop-promotions.tsx", import.meta.url),
      "utf8",
    );

    expect(workspaceCard).toContain('t["com.myoxus.syncing"]()');
    expect(workspaceCard).toContain(
      't["com.myoxus.settings.workspace.state.cloud"]()',
    );
    expect(workspaceCard).toContain(
      't["com.myoxus.settings.workspace.state.local"]()',
    );
    expect(workspaceCard).toContain(
      't["com.myoxus.settings.workspace.state.wait-for-upload"]()',
    );
    expect(workspaceCard).toContain(
      't["com.myoxus.settings.workspace.state.offline"]()',
    );
    expect(workspaceCard).not.toContain("Syncing...");
    expect(workspaceCard).not.toContain("Wait for upload");
    expect(downloadButton).toContain(
      't["com.myoxus.other-page.nav.download-app"]()',
    );
    expect(downloadButton).not.toContain(">Download App<");
  });
});
