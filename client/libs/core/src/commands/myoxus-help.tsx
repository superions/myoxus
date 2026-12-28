import type { useI18n } from "@myoxus/i18n";

import type { WorkspaceDialogService } from "../modules/dialogs";
import type { UrlService } from "../modules/url";

/**
 * Legacy AFFiNE cloud help commands (`whats-new` / `contact-us`) were retired
 * from the self-hosted Myoxus command palette. Keep the registration hook as a
 * no-op so callers stay source-compatible without exposing dead actions.
 */
export function registerMyoxusHelpCommands(_deps: {
  t: ReturnType<typeof useI18n>;
  urlService: UrlService;
  workspaceDialogService: WorkspaceDialogService;
}) {
  return () => {};
}
