import type { Workspace } from "@myoxus/core/modules/workspace";
import { I18n } from "@myoxus/i18n";

/** Wait for local writes and their server acknowledgement, not merely loading. */
export async function waitForDocumentVersionSync(
  workspace: Workspace,
  docId: string,
  externalSignal?: AbortSignal,
) {
  if (externalSignal?.aborted) {
    throw new DOMException("Aborted", "AbortError");
  }
  const controller = new AbortController();
  const onExternalAbort = () => controller.abort();
  externalSignal?.addEventListener("abort", onExternalAbort, { once: true });
  const timeout = setTimeout(() => controller.abort(), 30_000);
  try {
    await workspace.engine.doc.waitForSynced(workspace.id, controller.signal);
    await workspace.engine.doc.waitForSynced(docId, controller.signal);
  } catch (cause) {
    if (externalSignal?.aborted) {
      throw new DOMException("Aborted", "AbortError");
    }
    throw new Error(I18n.t("com.myoxus.common.document-sync-required"), {
      cause,
    });
  } finally {
    clearTimeout(timeout);
    externalSignal?.removeEventListener("abort", onExternalAbort);
  }
}
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
