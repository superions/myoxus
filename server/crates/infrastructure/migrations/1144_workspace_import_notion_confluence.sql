-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Extend workspace_imports.selected_format to admit Notion Workspace ZIP and
-- Confluence Space ZIP imports while keeping `workspace_imports_existing_format_guard`
-- restricted to `okf_bundle` so new formats fail closed on `existing_workspace`.
ALTER TABLE public.workspace_imports
  DROP CONSTRAINT IF EXISTS workspace_imports_selected_format_check,
  ADD CONSTRAINT workspace_imports_selected_format_check
    CHECK (selected_format IN ('auto', 'obsidian_zip', 'okf_bundle', 'notion_zip', 'confluence_zip'));
