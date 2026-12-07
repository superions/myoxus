import { DebugLogger } from "@myoxus/debug";
import { LiveData } from "@myoxus/infra";
import { createMyoxusHotkeyHandler } from "@myoxus/ui-facade";

import {
  detectKeybindingConflicts,
  KEYMAP_OVERRIDES_STORAGE_KEY,
  KEYMAP_PRESET_STORAGE_KEY,
  type KeymapPreset,
  OBSIDIAN_KEYMAP_OVERRIDES,
} from "../keybindings";
import {
  createMyoxusCommand,
  type KeybindingOptions,
  type MyoxusCommand,
  type MyoxusCommandOptions,
} from "./command";

const commandLogger = new DebugLogger("command:registry");

interface KeyBindingListenerOptions {
  /**
   * Key presses will listen to this event (default: "keydown").
   */
  event?: "keydown" | "keyup";

  /**
   * Whether to capture the event during the capture phase (default: false).
   */
  capture?: boolean;
}

interface RegisteredCommandEntry {
  command: MyoxusCommand;
  defaultKeyBinding: KeybindingOptions | undefined;
  unsubKb: (() => void) | undefined;
}

function readStoredPreset(): KeymapPreset {
  try {
    const raw =
      typeof localStorage !== "undefined"
        ? localStorage.getItem(KEYMAP_PRESET_STORAGE_KEY)
        : null;
    return raw === "obsidian" ? "obsidian" : "default";
  } catch {
    return "default";
  }
}

function writeStoredPreset(preset: KeymapPreset) {
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(KEYMAP_PRESET_STORAGE_KEY, preset);
    }
  } catch {
    // Ignore restricted storage environments.
  }
}

function readStoredOverrides(): Record<string, string | null> {
  try {
    const raw =
      typeof localStorage !== "undefined"
        ? localStorage.getItem(KEYMAP_OVERRIDES_STORAGE_KEY)
        : null;
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return {};
    }
    const clean: Record<string, string | null> = {};
    for (const [key, value] of Object.entries(
      parsed as Record<string, unknown>,
    )) {
      if (typeof value === "string" || value === null) {
        clean[key] = value;
      }
    }
    return clean;
  } catch {
    return {};
  }
}

function writeStoredOverrides(overrides: Record<string, string | null>) {
  try {
    if (typeof localStorage !== "undefined") {
      if (Object.keys(overrides).length === 0) {
        localStorage.removeItem(KEYMAP_OVERRIDES_STORAGE_KEY);
      } else {
        localStorage.setItem(
          KEYMAP_OVERRIDES_STORAGE_KEY,
          JSON.stringify(overrides),
        );
      }
    }
  } catch {
    // Ignore restricted storage environments.
  }
}

const bindKeys = (
  target: Window | HTMLElement,
  keybinding: string,
  handler: (event: KeyboardEvent) => void,
  options: KeyBindingListenerOptions = {},
) => {
  const event = options.event ?? "keydown";
  const onKeyEvent = createMyoxusHotkeyHandler([[keybinding, handler]]);
  const listener: EventListener = (nativeEvent) => {
    onKeyEvent(nativeEvent as KeyboardEvent);
  };
  target.addEventListener(event, listener, options.capture);
  return () => {
    target.removeEventListener(event, listener, options.capture);
  };
};

export interface KeymapPersistencePatch {
  readonly keymapPreset?: KeymapPreset;
  readonly hotkeyOverrides?: Record<string, string | null> | null;
}

export type KeymapPersistenceHandler = (patch: KeymapPersistencePatch) => void;

function overridesEqual(
  left: Record<string, string | null>,
  right: Record<string, string | null>,
): boolean {
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  return leftKeys.every(
    (key) =>
      Object.prototype.hasOwnProperty.call(right, key) &&
      left[key] === right[key],
  );
}

export class MyoxusCommandRegistryImpl {
  readonly commands: Map<string, MyoxusCommand> = new Map();
  private readonly entries: Map<string, RegisteredCommandEntry> = new Map();
  private persistenceHandler: KeymapPersistenceHandler | null = null;

  /**
   * Monotonic registry revision for consumers that render command-backed UI.
   *
   * Commands are registered by mounted workspace capabilities. Reading only
   * `getAll()` during render would leave early-mounted menus permanently empty,
   * so consumers subscribe to this revision and still execute the canonical
   * registry entries rather than copying command state.
   */
  readonly revision$ = new LiveData(0);
  readonly preset$ = new LiveData<KeymapPreset>(readStoredPreset());
  readonly overrides$ = new LiveData<Record<string, string | null>>(
    readStoredOverrides(),
  );

  private resolveKeyBinding(
    commandId: string,
    defaultKeyBinding: KeybindingOptions | undefined,
  ): { options: KeybindingOptions | undefined; isCustomized: boolean } {
    const overrides = this.overrides$.value;
    if (Object.prototype.hasOwnProperty.call(overrides, commandId)) {
      const custom = overrides[commandId];
      if (!custom) {
        return { options: undefined, isCustomized: true };
      }
      return {
        options: {
          binding: custom,
          capture: defaultKeyBinding?.capture ?? true,
        },
        isCustomized: true,
      };
    }

    if (
      this.preset$.value === "obsidian" &&
      Object.prototype.hasOwnProperty.call(OBSIDIAN_KEYMAP_OVERRIDES, commandId)
    ) {
      return {
        options: {
          binding: OBSIDIAN_KEYMAP_OVERRIDES[commandId]!,
          capture: defaultKeyBinding?.capture ?? true,
        },
        isCustomized: false,
      };
    }

    return { options: defaultKeyBinding, isCustomized: false };
  }

  private attachKeyBinding(entry: RegisteredCommandEntry) {
    entry.unsubKb?.();
    entry.unsubKb = undefined;

    const { options: resolved } = this.resolveKeyBinding(
      entry.command.id,
      entry.defaultKeyBinding,
    );
    (entry.command as { keyBinding?: KeybindingOptions }).keyBinding = resolved;

    if (resolved && !resolved.skipRegister && typeof window !== "undefined") {
      entry.unsubKb = bindKeys(
        window,
        resolved.binding,
        (event) => {
          event.preventDefault();
          entry.command.run()?.catch((error) => {
            console.error(`Failed to run command [${entry.command.id}]`, error);
          });
        },
        {
          capture: resolved.capture,
        },
      );
    }
  }

  private rebindAll() {
    for (const entry of this.entries.values()) {
      this.attachKeyBinding(entry);
    }
    this.revision$.next(this.revision$.value + 1);
  }

  register(options: MyoxusCommandOptions) {
    if (this.commands.has(options.id)) {
      commandLogger.warn(`Command ${options.id} already registered.`);
      return () => {};
    }
    const command = createMyoxusCommand(options);
    const defaultKeyBinding = command.keyBinding
      ? { ...command.keyBinding }
      : undefined;
    const entry: RegisteredCommandEntry = {
      command,
      defaultKeyBinding,
      unsubKb: undefined,
    };

    this.commands.set(command.id, command);
    this.entries.set(command.id, entry);
    this.attachKeyBinding(entry);
    this.revision$.next(this.revision$.value + 1);

    commandLogger.debug(`Registered command ${command.id}`);
    return () => {
      entry.unsubKb?.();
      this.entries.delete(command.id);
      this.commands.delete(command.id);
      this.revision$.next(this.revision$.value + 1);
      commandLogger.debug(`Unregistered command ${command.id}`);
    };
  }

  setPersistenceHandler(handler: KeymapPersistenceHandler | null) {
    this.persistenceHandler = handler;
  }

  /**
   * Hydrates keymap preset and hotkey overrides from server-authoritative
   * UserPreferences without triggering a writeback.
   */
  hydrateFromServer(
    preset: KeymapPreset,
    overrides: Record<string, string | null>,
  ) {
    const presetChanged = this.preset$.value !== preset;
    const overridesChanged = !overridesEqual(this.overrides$.value, overrides);
    if (!presetChanged && !overridesChanged) return;
    if (presetChanged) {
      this.preset$.next(preset);
      writeStoredPreset(preset);
    }
    if (overridesChanged) {
      const copy = { ...overrides };
      this.overrides$.next(copy);
      writeStoredOverrides(copy);
    }
    this.rebindAll();
  }

  setPreset(preset: KeymapPreset) {
    if (this.preset$.value === preset) return;
    this.preset$.next(preset);
    writeStoredPreset(preset);
    this.rebindAll();
    this.persistenceHandler?.({ keymapPreset: preset });
  }

  setOverride(commandId: string, binding: string | null) {
    const next = { ...this.overrides$.value, [commandId]: binding };
    this.overrides$.next(next);
    writeStoredOverrides(next);
    const entry = this.entries.get(commandId);
    if (entry) {
      this.attachKeyBinding(entry);
    }
    this.revision$.next(this.revision$.value + 1);
    this.persistenceHandler?.({ hotkeyOverrides: next });
  }

  resetOverride(commandId: string) {
    if (
      !Object.prototype.hasOwnProperty.call(this.overrides$.value, commandId)
    ) {
      return;
    }
    const next = { ...this.overrides$.value };
    delete next[commandId];
    this.overrides$.next(next);
    writeStoredOverrides(next);
    const entry = this.entries.get(commandId);
    if (entry) {
      this.attachKeyBinding(entry);
    }
    this.revision$.next(this.revision$.value + 1);
    this.persistenceHandler?.({
      hotkeyOverrides: Object.keys(next).length > 0 ? next : null,
    });
  }

  resetAllOverrides() {
    if (Object.keys(this.overrides$.value).length === 0) return;
    this.overrides$.next({});
    writeStoredOverrides({});
    this.rebindAll();
    this.persistenceHandler?.({ hotkeyOverrides: null });
  }

  hasCustomOverride(commandId: string): boolean {
    return Object.prototype.hasOwnProperty.call(
      this.overrides$.value,
      commandId,
    );
  }

  getDefaultBinding(commandId: string): string | undefined {
    return this.entries.get(commandId)?.defaultKeyBinding?.binding;
  }

  getEffectiveBinding(commandId: string): string | undefined {
    return this.commands.get(commandId)?.keyBinding?.binding;
  }

  getConflicts(): Map<string, string[]> {
    const active = new Map<string, string>();
    for (const [id, command] of this.commands) {
      if (command.keyBinding?.binding) {
        active.set(id, command.keyBinding.binding);
      }
    }
    return detectKeybindingConflicts(active);
  }

  get(id: string): MyoxusCommand | undefined {
    if (!this.commands.has(id)) {
      commandLogger.warn(`Command ${id} not registered.`);
      return undefined;
    }
    return this.commands.get(id);
  }

  getAll(): MyoxusCommand[] {
    return Array.from(this.commands.values());
  }
}

export const MyoxusCommandRegistry = new MyoxusCommandRegistryImpl();

export function registerMyoxusCommand(options: MyoxusCommandOptions) {
  return MyoxusCommandRegistry.register(options);
}
