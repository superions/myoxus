// SPDX-License-Identifier: AGPL-3.0-or-later

import { mountConnectorLabelEditor } from "@virgultum/canvas/gfx";
import type { ConnectorElementModel } from "@virgultum/core/models";
import type { BlockComponent } from "@virgultum/core/runtime";

type MermaidInlineConnectorLabelEditorHost = {
  getViewportElement(): Element | null;
  scheduleProjectionOwnerSourceSync(): void;
  setConnectorLabelEditActive(active: boolean): void;
};

export type { MermaidInlineConnectorLabelEditorHost };

/**
 * Opens the native GFX connector-label editor for Mermaid owner connectors.
 *
 * Mermaid keeps source authoritative, but visible connector labels are user
 * content. This controller only bridges the existing GFX label editor to the
 * owner source-sync scheduler; it intentionally does not introduce a
 * Mermaid-specific label widget or toolbar-only editing path.
 */
export class MermaidInlineConnectorLabelEditorController {
  private static readonly connectorLabelEditorSelector =
    "edgeless-connector-label-editor";

  private readonly cleanups = new Map<string, () => void>();

  constructor(private readonly host: MermaidInlineConnectorLabelEditorHost) {}

  dispose() {
    this.host.setConnectorLabelEditActive(false);
    for (const cleanup of this.cleanups.values()) {
      cleanup();
    }
    this.cleanups.clear();
  }

  hasActiveEditor(editorHost?: Element | null) {
    return Boolean(
      (editorHost ?? this.host.getViewportElement())?.querySelector(
        MermaidInlineConnectorLabelEditorController.connectorLabelEditorSelector,
      ),
    );
  }

  start({
    connector,
    editorHost,
    point,
  }: {
    connector: ConnectorElementModel;
    editorHost: BlockComponent;
    point?: [number, number];
  }) {
    if (!editorHost.querySelector(".edgeless-mount-point")) {
      const mountPoint = document.createElement("div");
      mountPoint.className =
        "edgeless-mount-point myoxus-mermaid-inline-mount-point";
      editorHost.append(mountPoint);
    }

    if (this.hasActiveEditor(editorHost)) return;

    this.host.setConnectorLabelEditActive(true);
    try {
      mountConnectorLabelEditor(connector, editorHost, point);
    } catch (error) {
      this.host.setConnectorLabelEditActive(false);
      throw error;
    }
    this.focus(editorHost);
    this.observeTextEdit(connector, editorHost);
  }

  private focus(editorHost: BlockComponent, attempts = 0) {
    const connectorEditor = editorHost.querySelector(
      MermaidInlineConnectorLabelEditorController.connectorLabelEditorSelector,
    ) as
      | (HTMLElement & {
          updateComplete?: Promise<unknown>;
        })
      | null;
    const richText = connectorEditor?.querySelector("rich-text") as
      | (HTMLElement & {
          inlineEditor?: {
            focusEnd?: () => void;
            rootElement?: HTMLElement | null;
          };
        })
      | null;
    const inlineEditor =
      richText?.inlineEditor?.rootElement ??
      (connectorEditor?.querySelector(".inline-editor") as HTMLElement | null);

    richText?.inlineEditor?.focusEnd?.();
    inlineEditor?.focus({ preventScroll: true });
    if (
      inlineEditor &&
      (document.activeElement === inlineEditor ||
        inlineEditor.contains(document.activeElement))
    ) {
      return;
    }
    if (attempts >= 16) return;

    requestAnimationFrame(() => this.focus(editorHost, attempts + 1));
    connectorEditor?.updateComplete
      ?.then(() => this.focus(editorHost, attempts + 1))
      .catch(console.error);
  }

  private observeTextEdit(
    connector: ConnectorElementModel,
    editorHost: BlockComponent,
  ) {
    this.cleanups.get(connector.id)?.();

    let settled = false;
    const syncLabelToSource = () => {
      if (settled) return;
      settled = true;
      this.host.setConnectorLabelEditActive(false);
      this.host.scheduleProjectionOwnerSourceSync();
    };
    const restoreViewportFocus = () => {
      queueMicrotask(() => {
        const viewport = this.host.getViewportElement();
        if (viewport instanceof HTMLElement && viewport.isConnected) {
          viewport.focus({ preventScroll: true });
        }
      });
    };
    const finishIfClosed = () => {
      if (!this.hasActiveEditor(editorHost)) {
        syncLabelToSource();
        cleanup();
        restoreViewportFocus();
        return true;
      }
      return false;
    };
    const mutationObserver = new MutationObserver(() => {
      finishIfClosed();
    });
    mutationObserver.observe(editorHost, { childList: true, subtree: true });

    const cleanup = () => {
      mutationObserver.disconnect();
      this.cleanups.delete(connector.id);
    };
    this.cleanups.set(connector.id, cleanup);

    // If the connector editor failed to mount or closed synchronously before
    // the observer attached, release the editing lock immediately so future
    // Visual -> Source syncs are never permanently blocked.
    queueMicrotask(() => {
      if (!settled) finishIfClosed();
    });
  }
}
