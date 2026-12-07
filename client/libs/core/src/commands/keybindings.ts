// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

export type KeymapPreset = "default" | "obsidian";

export const KEYMAP_PRESET_STORAGE_KEY = "myoxus:keymap:preset";
export const KEYMAP_OVERRIDES_STORAGE_KEY = "myoxus:keymap:overrides";

/**
 * Obsidian-compatible shortcut overrides applied when the user selects the
 * `obsidian` keymap preset. Individual custom overrides still take precedence.
 */
export const OBSIDIAN_KEYMAP_OVERRIDES: Readonly<Record<string, string>> = {
  "myoxus:show-quick-search": "$mod+O",
  "myoxus:show-command-palette": "$mod+P",
  "editor:page-toggle-reading-mode": "$mod+E",
  "myoxus:goto-graph": "$mod+G",
  "myoxus:today-journal": "Alt+KeyD",
  "myoxus:global-search": "$mod+Shift+F",
};

const MODIFIER_KEYS = new Set([
  "Shift",
  "Control",
  "Alt",
  "Meta",
  "AltGraph",
  "CapsLock",
  "OS",
]);

function isMacPlatform(): boolean {
  const envIsMac = (globalThis as { environment?: { isMacOs?: boolean } })
    .environment?.isMacOs;
  if (typeof envIsMac === "boolean") return envIsMac;
  if (typeof navigator === "object") {
    return /Mac|iPod|iPhone|iPad/i.test(navigator.platform ?? "");
  }
  return false;
}

/**
 * Normalizes a keybinding string into a canonical comparable form so
 * `$mod+KeyK`, `$mod+k`, and `Shift+$mod+K` compare consistently for conflict
 * detection and persistence.
 */
export function normalizeKeybinding(raw: string): string {
  const parts = raw
    .split("+")
    .map((part) => part.trim())
    .filter(Boolean);
  if (parts.length === 0) return "";

  let hasMod = false;
  let hasCtrl = false;
  let hasAlt = false;
  let hasShift = false;
  let key = "";

  for (const part of parts) {
    const lower = part.toLowerCase();
    if (lower === "$mod" || lower === "mod" || lower === "meta") {
      hasMod = true;
    } else if (lower === "ctrl" || lower === "control") {
      hasCtrl = true;
    } else if (lower === "alt" || lower === "option") {
      hasAlt = true;
    } else if (lower === "shift") {
      hasShift = true;
    } else if (/^key([a-z])$/i.test(part)) {
      key = part.slice(3).toUpperCase();
    } else if (/^digit([0-9])$/i.test(part)) {
      key = part.slice(5);
    } else if (part.length === 1) {
      key = part.toUpperCase();
    } else {
      key = part;
    }
  }

  if (!key) return "";
  const ordered: string[] = [];
  if (hasMod) ordered.push("$mod");
  if (hasCtrl) ordered.push("Ctrl");
  if (hasAlt) ordered.push("Alt");
  if (hasShift) ordered.push("Shift");
  ordered.push(key);
  return ordered.join("+");
}

/**
 * Converts a live DOM `KeyboardEvent` into a Myoxus command binding string
 * suitable for `createMyoxusHotkeyHandler`. Returns `null` for bare modifier
 * presses or Escape (which cancels recording).
 */
export function keyboardEventToBinding(
  event: Pick<
    KeyboardEvent,
    "key" | "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey"
  >,
): string | null {
  if (event.key === "Escape" || MODIFIER_KEYS.has(event.key)) {
    return null;
  }

  const mac = isMacPlatform();
  const primaryPressed = mac ? event.metaKey : event.ctrlKey;
  const secondaryCtrl = mac && event.ctrlKey;

  const modifiers: string[] = [];
  if (primaryPressed) modifiers.push("$mod");
  if (secondaryCtrl) modifiers.push("Ctrl");
  if (event.altKey) modifiers.push("Alt");
  if (event.shiftKey) modifiers.push("Shift");

  // Require at least one modifier for letter/digit/symbol bindings unless it's a function key.
  const isFunctionKey = /^F([1-9]|1[0-2])$/i.test(event.key);
  if (modifiers.length === 0 && !isFunctionKey) {
    return null;
  }

  let keyToken = "";
  const letterCode = /^Key([A-Z])$/.exec(event.code ?? "");
  const digitCode = /^Digit([0-9])$/.exec(event.code ?? "");
  if (letterCode) {
    // Use physical `KeyX` when Alt is held so macOS Option dead-key output (e.g. ∂) still matches.
    keyToken = event.altKey ? `Key${letterCode[1]}` : letterCode[1];
  } else if (digitCode) {
    keyToken = digitCode[1];
  } else if (event.key === " ") {
    keyToken = "Space";
  } else if (event.key.length === 1) {
    keyToken = event.key.toUpperCase();
  } else {
    keyToken = event.key;
  }

  return [...modifiers, keyToken].join("+");
}

/** Formats a Myoxus binding string into display keycap tokens for the current OS. */
export function formatBindingTokens(
  binding: string,
  mac: boolean = isMacPlatform(),
): string[] {
  return binding
    .split("+")
    .map((p) => p.trim())
    .filter(Boolean)
    .map((token) => {
      const lower = token.toLowerCase();
      if (lower === "$mod" || lower === "mod") return mac ? "⌘" : "Ctrl";
      if (lower === "meta") return mac ? "⌘" : "Meta";
      if (lower === "ctrl" || lower === "control") return mac ? "⌃" : "Ctrl";
      if (lower === "shift") return mac ? "⇧" : "Shift";
      if (lower === "alt" || lower === "option") return mac ? "⌥" : "Alt";
      if (token === "ArrowUp") return "↑";
      if (token === "ArrowDown") return "↓";
      if (token === "ArrowLeft") return "←";
      if (token === "ArrowRight") return "→";
      if (token === "Enter") return "↵";
      if (/^Key[A-Z]$/i.test(token)) return token.slice(3).toUpperCase();
      if (/^Digit[0-9]$/i.test(token)) return token.slice(5);
      return token.length === 1 ? token.toUpperCase() : token;
    });
}

/**
 * Returns a map from command ID to the IDs of all other commands sharing the
 * same normalized active shortcut.
 */
export function detectKeybindingConflicts(
  effectiveBindings: ReadonlyMap<string, string>,
): Map<string, string[]> {
  const byNormalized = new Map<string, string[]>();
  for (const [commandId, rawBinding] of effectiveBindings) {
    const normalized = normalizeKeybinding(rawBinding);
    if (!normalized) continue;
    const list = byNormalized.get(normalized) ?? [];
    list.push(commandId);
    byNormalized.set(normalized, list);
  }

  const conflicts = new Map<string, string[]>();
  for (const ids of byNormalized.values()) {
    if (ids.length < 2) continue;
    for (const id of ids) {
      conflicts.set(
        id,
        ids.filter((other) => other !== id),
      );
    }
  }
  return conflicts;
}
