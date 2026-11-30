// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { signal } from "@preact/signals-core";
import {
  ViewExtensionProvider,
  type ViewExtensionContext,
} from "@virgultum/core/extensions";
import type { RootBlockModel } from "@virgultum/core/models";
import {
  NativeEditorWidget,
  WidgetViewExtension,
  type BlockStdScope,
} from "@virgultum/core/runtime";
import {
  INLINE_ROOT_ATTR,
  type InlineEditor,
  type InlineRootElement,
} from "@virgultum/core/runtime/inline";
import {
  EditorChromeHostIdentifier,
  FeatureFlagService,
} from "@virgultum/core/services";
import { getViewportElement } from "@virgultum/core/utils";

import { highlightDocumentQuery } from "./document-picker-highlight.js";
import { DocumentPickerSession } from "./document-picker-session.js";
import {
  LinkedWidgetConfigExtension,
  MYOXUS_LINKED_DOC_WIDGET,
  getMenus,
  type LinkedDocContext,
  type LinkedDocViewExtensionOptions,
  type LinkedWidgetConfig,
} from "./document-link-sources.js";
import {
  DEFAULT_IGNORED_LINK_SELECTORS,
  DEFAULT_LINKED_DOC_TRIGGERS,
  handleLinkedDocBeforeInput,
  type LinkedDocShowOptions,
} from "./document-link-trigger.js";

export type { LinkedDocViewExtensionOptions };

const buildConfig = (std: BlockStdScope): LinkedWidgetConfig => ({
  triggerKeys: DEFAULT_LINKED_DOC_TRIGGERS,
  ignoreBlockTypes: ["myoxus:code"],
  ignoreSelector: DEFAULT_IGNORED_LINK_SELECTORS,
  convertTriggerKey: true,
  getMenus,
  mobile: {
    scrollContainer: getViewportElement(std.host) ?? window,
    scrollTopOffset: 46,
  },
  ...std.getOptional(LinkedWidgetConfigExtension.identifier),
});

const caretEditor = (range: Range | null): InlineEditor | null => {
  if (!range?.collapsed) return null;
  const n = range.commonAncestorContainer;
  const el = n instanceof Element ? n : n.parentElement;
  return (
    el?.closest<InlineRootElement>(`[${INLINE_ROOT_ATTR}]`)?.inlineEditor ??
    null
  );
};

/** Runtime widget host for `@`/`[[` linking in Notes, Edgeless Text, and Comment Editor. */
export class MyoxusLinkedDocWidget extends NativeEditorWidget<RootBlockModel> {
  private _teardown: (() => void) | null = null;
  private readonly _open$ = signal(false);

  get config(): LinkedWidgetConfig {
    return buildConfig(this.std);
  }

  override connectedCallback() {
    super.connectedCallback();
    this.handleEvent("beforeInput", (ctx) =>
      handleLinkedDocBeforeInput(
        {
          isActive: () => this._open$.peek(),
          config: this.config,
          getRange: () => this.std.host.range.value ?? null,
          show: (o) => this.show(o),
        },
        ctx.get("defaultState").event,
      ),
    );
  }

  override disconnectedCallback() {
    this._closeCurrent();
    super.disconnectedCallback();
  }

  private _closeCurrent(): void {
    const fn = this._teardown;
    this._teardown = null;
    this._open$.value = false;
    if (!fn) return;
    fn();
  }

  show(opts?: LinkedDocShowOptions): void {
    this._closeCurrent();
    const key = opts?.primaryTriggerKey ?? "@";
    const ed = opts?.inlineEditor ?? caretEditor(this.host.range.value ?? null);
    if (!ed) return;
    if (opts?.addTriggerKey) {
      const c = ed.getInlineRange();
      if (!c) return;
      ed.insertText({ index: c.index, length: 0 }, key);
      ed.setInlineRange({ index: c.index + key.length, length: 0 });
      const sub = ed.slots.inlineRangeSync.subscribe(() => {
        sub.unsubscribe();
        this.show({ ...opts, inlineEditor: ed, addTriggerKey: false });
      });
      return;
    }
    const startRange = ed.getInlineRange();
    if (!startRange || !ed.eventSource) return;
    let active = true;
    const context: LinkedDocContext = {
      std: this.std,
      inlineEditor: ed,
      startRange,
      triggerKey: key,
      config: this.config,
      close: () => {
        if (!active) return;
        active = false;
        this._closeCurrent();
      },
    };
    let releaseHL: (() => void) | null = null;
    let session: DocumentPickerSession | null = null;
    let portal: HTMLDivElement | null = null;
    let releaseHost: (() => void) | null = null;
    const release = () => {
      session?.cancel();
      releaseHost?.();
      portal?.remove();
      releaseHL?.();
    };
    try {
      this._open$.value = true;
      releaseHL = highlightDocumentQuery(context);
      const flags = this.std.store.get(FeatureFlagService);
      const docked =
        opts?.mode === "mobile" &&
        Boolean(flags.getFlag("enable_mobile_linked_doc_menu"));
      session = new DocumentPickerSession(
        context,
        docked ? "docked" : undefined,
      );
      if (!active) {
        release();
        this._open$.value = false;
        return;
      }
      portal = this.ownerDocument.createElement("div");
      this.ownerDocument.body.append(portal);
      releaseHost = this.std
        .get(EditorChromeHostIdentifier)
        .mountDocumentPicker(portal, session);
      if (!active) {
        release();
        this._open$.value = false;
        return;
      }
      this._teardown = () => {
        active = false;
        release();
      };
    } catch (error) {
      active = false;
      this._teardown = null;
      this._open$.value = false;
      release();
      throw error;
    } finally {
      if (!this._teardown) {
        this._open$.value = false;
      }
    }
  }
}

export const linkedDocWidget = WidgetViewExtension(
  "myoxus:page",
  MYOXUS_LINKED_DOC_WIDGET,
  MYOXUS_LINKED_DOC_WIDGET,
);

/** Registers the linked-document picker widget without routing function-valued options through Zod. */
export class LinkedDocViewExtension extends ViewExtensionProvider<LinkedDocViewExtensionOptions> {
  override name = MYOXUS_LINKED_DOC_WIDGET;
  override effect() {
    super.effect();
    if (!customElements.get(MYOXUS_LINKED_DOC_WIDGET)) {
      customElements.define(MYOXUS_LINKED_DOC_WIDGET, MyoxusLinkedDocWidget);
    }
  }
  override setup(
    ctx: ViewExtensionContext,
    options?: LinkedDocViewExtensionOptions,
  ) {
    super.setup(ctx);
    ctx.register(linkedDocWidget);
    if (options) ctx.register(LinkedWidgetConfigExtension(options));
  }
}

declare global {
  interface HTMLElementTagNameMap {
    [MYOXUS_LINKED_DOC_WIDGET]: MyoxusLinkedDocWidget;
  }
}
