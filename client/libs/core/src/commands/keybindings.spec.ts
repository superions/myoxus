// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { afterEach, describe, expect, test, vi } from "vitest";

import {
  detectKeybindingConflicts,
  formatBindingTokens,
  keyboardEventToBinding,
  normalizeKeybinding,
} from "./keybindings";
import { MyoxusCommandRegistry, registerMyoxusCommand } from "./registry";

describe("keybindings utilities and MyoxusCommandRegistry presets/overrides", () => {
  const cleanups: Array<() => void> = [];

  afterEach(() => {
    while (cleanups.length > 0) {
      cleanups.pop()?.();
    }
    MyoxusCommandRegistry.resetAllOverrides();
    MyoxusCommandRegistry.setPreset("default");
    localStorage.clear();
  });

  test("normalizes keybindings and detects conflicts accurately", () => {
    expect(normalizeKeybinding("$mod+KeyK")).toBe("$mod+K");
    expect(normalizeKeybinding("Shift+$mod+p")).toBe("$mod+Shift+P");
    expect(formatBindingTokens("Alt+KeyD", true)).toEqual(["⌥", "D"]);
    expect(formatBindingTokens("$mod+Shift+E", false)).toEqual([
      "Ctrl",
      "Shift",
      "E",
    ]);

    const conflicts = detectKeybindingConflicts(
      new Map([
        ["cmd:a", "$mod+KeyK"],
        ["cmd:b", "$mod+k"],
        ["cmd:c", "$mod+G"],
      ]),
    );
    expect(conflicts.get("cmd:a")).toEqual(["cmd:b"]);
    expect(conflicts.get("cmd:b")).toEqual(["cmd:a"]);
    expect(conflicts.has("cmd:c")).toBe(false);
  });

  test("captures physical Alt+KeyX bindings cleanly and ignores bare modifiers / Escape", () => {
    (globalThis as any).environment = { isMacOs: true };
    expect(
      keyboardEventToBinding({
        key: "Escape",
        code: "Escape",
        metaKey: false,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
      }),
    ).toBeNull();
    expect(
      keyboardEventToBinding({
        key: "Meta",
        code: "MetaLeft",
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
      }),
    ).toBeNull();
    expect(
      keyboardEventToBinding({
        key: "∂",
        code: "KeyD",
        metaKey: false,
        ctrlKey: false,
        altKey: true,
        shiftKey: false,
      }),
    ).toBe("Alt+KeyD");
    expect(
      keyboardEventToBinding({
        key: "o",
        code: "KeyO",
        metaKey: true,
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
      }),
    ).toBe("$mod+O");
  });

  test("switches to Obsidian preset and applies custom overrides with precedence", () => {
    const runQuickSearch = vi.fn();
    const runReading = vi.fn();
    cleanups.push(
      registerMyoxusCommand({
        id: "myoxus:show-quick-search",
        label: "Quick search",
        icon: null,
        keyBinding: "$mod+K",
        run: runQuickSearch,
      }),
    );
    cleanups.push(
      registerMyoxusCommand({
        id: "editor:page-toggle-reading-mode",
        label: "Toggle reading mode",
        icon: null,
        keyBinding: "$mod+Shift+E",
        run: runReading,
      }),
    );

    expect(
      MyoxusCommandRegistry.getEffectiveBinding("myoxus:show-quick-search"),
    ).toBe("$mod+K");
    expect(
      MyoxusCommandRegistry.getEffectiveBinding(
        "editor:page-toggle-reading-mode",
      ),
    ).toBe("$mod+Shift+E");

    MyoxusCommandRegistry.setPreset("obsidian");
    expect(
      MyoxusCommandRegistry.getEffectiveBinding("myoxus:show-quick-search"),
    ).toBe("$mod+O");
    expect(
      MyoxusCommandRegistry.getEffectiveBinding(
        "editor:page-toggle-reading-mode",
      ),
    ).toBe("$mod+E");

    MyoxusCommandRegistry.setOverride("myoxus:show-quick-search", "$mod+J");
    expect(
      MyoxusCommandRegistry.getEffectiveBinding("myoxus:show-quick-search"),
    ).toBe("$mod+J");
    expect(
      MyoxusCommandRegistry.hasCustomOverride("myoxus:show-quick-search"),
    ).toBe(true);

    MyoxusCommandRegistry.resetOverride("myoxus:show-quick-search");
    expect(
      MyoxusCommandRegistry.getEffectiveBinding("myoxus:show-quick-search"),
    ).toBe("$mod+O");

    MyoxusCommandRegistry.setPreset("default");
    expect(
      MyoxusCommandRegistry.getEffectiveBinding("myoxus:show-quick-search"),
    ).toBe("$mod+K");
  });

  test("hydrates from server without writeback and forwards user edits to persistence handler", () => {
    const persisted: unknown[] = [];
    MyoxusCommandRegistry.setPersistenceHandler((patch) =>
      persisted.push(patch),
    );
    cleanups.push(() => MyoxusCommandRegistry.setPersistenceHandler(null));
    cleanups.push(
      registerMyoxusCommand({
        id: "myoxus:goto-graph",
        label: "Open document graph",
        icon: null,
        run: vi.fn(),
      }),
    );

    MyoxusCommandRegistry.hydrateFromServer("obsidian", {
      "myoxus:goto-graph": "$mod+Shift+G",
    });
    expect(persisted).toEqual([]);
    expect(MyoxusCommandRegistry.preset$.value).toBe("obsidian");
    expect(MyoxusCommandRegistry.getEffectiveBinding("myoxus:goto-graph")).toBe(
      "$mod+Shift+G",
    );

    MyoxusCommandRegistry.setOverride("myoxus:goto-graph", null);
    expect(MyoxusCommandRegistry.getEffectiveBinding("myoxus:goto-graph")).toBe(
      undefined,
    );
    expect(persisted).toEqual([
      { hotkeyOverrides: { "myoxus:goto-graph": null } },
    ]);

    MyoxusCommandRegistry.resetAllOverrides();
    expect(persisted).toEqual([
      { hotkeyOverrides: { "myoxus:goto-graph": null } },
      { hotkeyOverrides: null },
    ]);
  });
});
