// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { signal } from "@preact/signals-core";
import { getInlineEditorByModel } from "@virgultum/content/rich-text";
import type { Container } from "@virgultum/core/primitives/di";
import {
  NativeEditorWidget,
  StdIdentifier,
  TextSelection,
  WidgetViewExtension,
  type BlockStdScope as Std,
  type UIEventStateContext,
} from "@virgultum/core/runtime";
import { InlineEditor } from "@virgultum/core/runtime/inline";
import {
  EditorChromeHostIdentifier,
  type EditorSlashControls,
} from "@virgultum/core/services";
import {
  SlashMenuConfigExtension,
  SlashMenuConfigIdentifier,
  type SlashMenuConfig as Cfg,
  type SlashMenuItem,
} from "@virgultum/core/slash-menu";
import { Extension } from "@virgultum/core/store";
import type { MyoxusInlineEditor } from "@virgultum/core/types";

import {
  defaultSlashMenuConfig,
  mergeSlashMenuConfigs,
  MYOXUS_SLASH_MENU_WIDGET as TAG,
  SLASH_TRIGGER_KEYS as KEYS,
} from "./slash-catalog.js";
import { SlashSession } from "./slash-session.js";

const selectedModel = (std: Std) => {
  const id = std.host.selection.find(TextSelection)?.blockId;
  return id
    ? (std.host.view.getBlock(id)?.model ??
        std.host.store.getBlock(id)?.model ??
        null)
    : null;
};

/** Registers the slash-menu widget on `myoxus:page` and aggregates all config providers. */
export class SlashMenuExtension extends Extension {
  readonly config: Cfg;
  static override setup(di: Container): void {
    WidgetViewExtension("myoxus:page", TAG, TAG).setup(di);
    SlashMenuConfigExtension("default", defaultSlashMenuConfig).setup(di);
    di.add(this, [StdIdentifier]);
  }
  constructor(readonly std: Std) {
    super();
    this.config = mergeSlashMenuConfigs(
      std.provider.getAll(SlashMenuConfigIdentifier),
    );
  }
}

/** Signal-backed slash trigger host mounting `SlashSession` through `EditorChromeHost`. */
export class MyoxusSlashMenuWidget extends NativeEditorWidget {
  private readonly _active$ = signal<SlashSession | null>(null);
  private _epoch = 0;
  configItemTransform: (i: SlashMenuItem) => SlashMenuItem = (i) => i;
  get config(): Cfg {
    return this.std.get(SlashMenuExtension).config;
  }

  override connectedCallback(): void {
    super.connectedCallback();
    this.handleEvent("beforeInput", (c) => this._onTrigger(c, false));
    this.handleEvent("compositionEnd", (c) => this._onTrigger(c, true));
    this.disposables.add(() => {
      this._epoch += 1;
      this._active$.peek()?.cancel();
      this._active$.value = null;
    });
  }

  readonly openAtCaret = (
    ed: InlineEditor,
    end?: number,
    present?: (c: EditorSlashControls | null) => void,
  ) => {
    const model =
      this.isConnected && !this.std.store.readonly
        ? selectedModel(this.std)
        : null;
    const ok =
      model &&
      getInlineEditorByModel(this.std, model) === ed &&
      !this.config.disableWhen?.({ model, std: this.std });
    const caret = ok ? ed.getInlineRange() : null;
    const pt = caret ? ed.getTextPoint(caret.index) : null;
    const head = pt
      ? end === undefined
        ? (pt[0].textContent ?? "").slice(0, pt[1])
        : ed.yText.toString().slice(0, end)
      : "";
    const key = KEYS.find((k) => head.endsWith(k));
    if (!model || !pt || !key) return;
    this._active$.peek()?.cancel();
    const s = new SlashSession(
      { model, std: this.std },
      ed,
      key,
      this.config,
      this.configItemTransform,
      end,
    );
    if (!s.getSnapshot().open) return void (this._active$.value = null);
    this._active$.value = s;
    const release = present
      ? undefined
      : this.std.getOptional(EditorChromeHostIdentifier)?.mountSlash(this, s);
    const stop = s.subscribe(() => {
      if (s.getSnapshot().open) return;
      stop();
      release?.();
      present?.(null);
      if (this._active$.peek() === s) this._active$.value = null;
    });
    present?.(s);
  };

  private _onTrigger(ctx: UIEventStateContext, fromCompose: boolean) {
    const ev = ctx.get("defaultState").event;
    const data = fromCompose
      ? (ev as CompositionEvent).data
      : ev instanceof InputEvent && !ev.isComposing
        ? ev.data
        : null;
    if (!data || !KEYS.some((k) => data.includes(k))) return;
    const el =
      ev.target instanceof HTMLElement
        ? (ev.target.closest(".inline-editor") as {
            inlineEditor?: MyoxusInlineEditor;
          } | null)
        : null;
    const m = selectedModel(this.std);
    const ed =
      el?.inlineEditor instanceof InlineEditor
        ? el.inlineEditor
        : m
          ? getInlineEditorByModel(this.std, m)
          : null;
    if (!ed) return;
    const token = ++this._epoch;
    if (fromCompose) return this.openAtCaret(ed);
    void ed
      .waitForUpdate()
      .then(() => token === this._epoch && this.openAtCaret(ed))
      .catch(console.error);
  }
}

export function registerSlashMenuWidget() {
  if (!customElements.get(TAG))
    customElements.define(TAG, MyoxusSlashMenuWidget);
}
declare global {
  interface HTMLElementTagNameMap {
    [TAG]: MyoxusSlashMenuWidget;
  }
}
