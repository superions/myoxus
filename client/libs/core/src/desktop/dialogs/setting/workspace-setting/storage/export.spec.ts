// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { describe, expect, test, vi } from "vitest";

vi.mock("../../general-setting", () => ({
  GeneralSetting: () => null,
}));
vi.mock("../../account-setting", () => ({
  AccountSetting: () => null,
}));
vi.mock("../../setting-sidebar", () => ({
  UserSettingsSidebar: () => null,
}));

import {
  isUnusedBlobsNotCurrentError,
  UNUSED_BLOBS_NOT_CURRENT_CODE,
  UnusedBlobsNotCurrentError,
} from "@myoxus/core/modules/blob-management/entity/unused-blobs";

import { filterStaticGeneralShortcuts } from "../../general-setting/shortcuts";
import { requestObsidianVault } from "../../schema-ui/workspace-storage";
import { resolveVisibleUserSettingTab } from "../../user-settings-dialog";

describe("Obsidian vault workspace export", () => {
  test("downloads opaque authenticated ZIP bytes from the server owner", async () => {
    const zip = new Blob(["PK vault"], { type: "application/zip" });
    const fetcher = vi.fn(async () => new Response(zip, { status: 200 }));

    const result = await requestObsidianVault("workspace/id", fetcher);

    expect(fetcher).toHaveBeenCalledWith(
      "/api/workspaces/workspace%2Fid/export/obsidian-vault",
      { credentials: "include" },
    );
    expect(result.type).toBe("application/zip");
    expect(await result.text()).toBe("PK vault");
  });

  test("rejects failed exports instead of downloading partial content", async () => {
    const fetcher = vi.fn(async () => new Response(null, { status: 409 }));
    await expect(requestObsidianVault("workspace", fetcher)).rejects.toThrow(
      "Vault export failed (409)",
    );
  });
});

describe("Phase 4 settings contracts", () => {
  test("UnusedBlobsNotCurrentError exposes stable freshness fence detection", () => {
    const err = new UnusedBlobsNotCurrentError();
    expect(err.code).toBe(UNUSED_BLOBS_NOT_CURRENT_CODE);
    expect(isUnusedBlobsNotCurrentError(err)).toBe(true);
    expect(
      isUnusedBlobsNotCurrentError({ code: UNUSED_BLOBS_NOT_CURRENT_CODE }),
    ).toBe(true);
    expect(isUnusedBlobsNotCurrentError(new Error("other"))).toBe(false);
    expect(isUnusedBlobsNotCurrentError(null)).toBe(false);
  });

  test("resolveVisibleUserSettingTab redirects unauthenticated deep links away from auth-only tabs", () => {
    expect(resolveVisibleUserSettingTab("security", "unauthenticated")).toBe(
      "appearance",
    );
    expect(resolveVisibleUserSettingTab("account", "unauthenticated")).toBe(
      "appearance",
    );
    expect(
      resolveVisibleUserSettingTab("notifications", "unauthenticated"),
    ).toBe("appearance");
    expect(resolveVisibleUserSettingTab("security", "checking")).toBeNull();
    expect(resolveVisibleUserSettingTab("security", "authenticated")).toBe(
      "security",
    );
    expect(resolveVisibleUserSettingTab("appearance", "unauthenticated")).toBe(
      "appearance",
    );
  });

  test("filterStaticGeneralShortcuts keeps untitled copy-link row and never resurrects rebound/preset commands", () => {
    const staticShortcuts = {
      Abbrechen: ["ESC"],
      Schnellsuche: ["Ctrl", "K"],
      Zurück: ["Ctrl", "["],
      "Privaten Link kopieren": ["Ctrl", "Shift", "C"],
    };
    const ownedIds = new Map([
      ["Schnellsuche", "myoxus:show-quick-search"],
      ["Zurück", "myoxus:shortcut-history-go-back"],
    ]);
    const filtered = filterStaticGeneralShortcuts(staticShortcuts, ownedIds, [
      // Obsidian preset rebinds quick-search from $mod+K to $mod+O:
      {
        id: "myoxus:show-quick-search",
        label: { title: "Schnellsuche" },
        keyBinding: { binding: "$mod+O" },
      },
      // User unbound go-back:
      {
        id: "myoxus:shortcut-history-go-back",
        label: { title: "Zurück" },
        keyBinding: null,
      },
      // Context-scoped command with empty title is excluded from CustomizableHotkeysSection:
      {
        id: "affine:share-private-link:doc-1",
        label: { title: "" },
        keyBinding: { binding: "$mod+Shift+c" },
      },
    ]);

    expect(Object.keys(filtered)).toEqual([
      "Abbrechen",
      "Privaten Link kopieren",
    ]);
  });
});
